"""Build bounded, read-only task context from explicitly reviewed Git paths."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess
import sys

from rades.ledger import canonical
from rades.studio_chain import SHA


MAX_PACKET_BYTES = 32_768
MAX_FILE_BYTES = 512 * 1024
MAX_SOURCE_BYTES = 2 * 1024 * 1024
MAX_REQUEST_BYTES = 64 * 1024
MAX_PATHS = 16
MAX_MATCHES = 4
ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.:/-]{0,127}")
PATH = re.compile(r"[A-Za-z0-9_./-]{1,240}")
PRIVATE_PATH_PARTS = {".git", ".rades", ".ssh", ".aws", ".gnupg", ".kube", ".npmrc", ".netrc"}
PRIVATE_SUFFIXES = {".pem", ".key", ".p12", ".pfx", ".keystore", ".sqlite", ".db"}
SECRET_SHAPE = re.compile(
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----"
    r"|\b(?:gh[pousr]_[A-Za-z0-9]{28,}|github_pat_[A-Za-z0-9_]{30,}|AKIA[A-Z0-9]{16})\b"
    r"|\bsk-(?:proj-)?[A-Za-z0-9_-]{24,}\b"
    r"|\bBearer[ \t]+[A-Za-z0-9._~-]{24,}\b"
    r"|\b(?:password|api_key|access_token|client_secret)\s*[:=]\s*[\"'][A-Za-z0-9._~-]{16,}[\"']",
    re.IGNORECASE,
)
CONTROL = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]")


def _bytes(text):
    try:
        return text.encode("utf-8")
    except UnicodeEncodeError as error:
        raise ValueError("Context requires valid UTF-8 text") from error


def _hash(data):
    return hashlib.sha256(data).hexdigest()


def _check_text(value):
    if CONTROL.search(value) or SECRET_SHAPE.search(value):
        raise ValueError("Context contains a control character or recognizable credential")


def _bounded_text(value, maximum):
    if not isinstance(value, str) or not value.strip() or len(_bytes(value)) > maximum:
        raise ValueError("Task metadata must be nonempty bounded text")
    _check_text(value)
    return value


def _integer(value, minimum, maximum):
    if type(value) is not int or not minimum <= value <= maximum:
        raise ValueError("Invalid context limit or line coordinate")
    return value


def _identifier(value):
    if not isinstance(value, str) or not ID.fullmatch(value):
        raise ValueError("Invalid context identifier")
    _check_text(value)
    if re.fullmatch(r"[a-fA-F0-9]{48}", value):
        raise ValueError("A context identifier cannot contain lease material")
    return value


def _entries(values, convert):
    if not isinstance(values, list) or len(values) > MAX_PATHS:
        raise ValueError("Invalid or oversized context list")
    return [convert(value) for value in values]


def _task(task):
    fields = {"id", "objective", "acceptance", "after", "evidence", "constraints", "budget"}
    if not isinstance(task, dict) or set(task) != fields:
        raise ValueError("Invalid context task fields")
    budget = task["budget"]
    if (not isinstance(budget, dict) or "context_bytes" not in budget
            or set(budget) - {"context_bytes", "tokens", "model_calls"}):
        raise ValueError("Invalid context budget fields")
    limits = {
        key: _integer(value, 1, MAX_PACKET_BYTES) if key == "context_bytes"
        else _integer(value, 0, 1_000_000_000)
        for key, value in budget.items()
    }
    acceptance = _entries(task["acceptance"], lambda item: _bounded_text(item, 512))
    if not acceptance:
        raise ValueError("A context task needs at least one acceptance criterion")
    return {
        "id": _identifier(task["id"]), "objective": _bounded_text(task["objective"], 1024),
        "acceptance": acceptance, "after": _entries(task["after"], _identifier),
        "evidence": _entries(task["evidence"], _identifier),
        "constraints": _entries(task["constraints"], lambda item: _bounded_text(item, 512)),
        "budget": limits,
    }


def _path(value):
    if not isinstance(value, str) or not PATH.fullmatch(value):
        raise ValueError("Context requires a literal relative Git path")
    _check_text(value)
    parts = value.lower().split("/")
    if (any(part in {"", ".", ".."} or part in PRIVATE_PATH_PARTS or part.startswith(".env") for part in parts)
            or PurePosixPath(value.lower()).suffix in PRIVATE_SUFFIXES):
        raise ValueError("Context path is private or outside the reviewed scope")
    return value


def _git(root, *args):
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env.update(GIT_NO_LAZY_FETCH="1", GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0")
    try:
        return subprocess.run(
            ["git", "--no-replace-objects", "--literal-pathspecs", *args], cwd=root, env=env,
            check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=8,
        ).stdout
    except (OSError, subprocess.SubprocessError) as error:
        raise ValueError("The requested Git context is unavailable") from error


def _blobs(root, head, paths):
    if not isinstance(head, str) or not SHA.fullmatch(head) or _git(root, "cat-file", "-t", head).strip() != b"commit":
        raise ValueError("Context requires an exact locally available commit SHA")
    entries = _git(root, "ls-tree", "--full-tree", "-l", "-z", head, "--", *paths)
    blobs = {}
    for record in filter(None, entries.split(b"\0")):
        metadata, path = record.split(b"\t", 1)
        mode, kind, oid, size = metadata.split()
        if mode not in (b"100644", b"100755") or kind != b"blob":
            raise ValueError("Context can reference only regular committed files")
        blobs[path.decode("ascii")] = (oid.decode("ascii"), _integer(int(size), 0, MAX_FILE_BYTES))
    if set(blobs) != set(paths):
        raise ValueError("A reviewed path is missing from the selected commit")
    if sum(size for _, size in blobs.values()) > MAX_SOURCE_BYTES:
        raise ValueError("Reviewed sources exceed the context read limit")
    return blobs


def _selection(raw):
    if not isinstance(raw, dict) or "path" not in raw:
        raise ValueError("Invalid context selection")
    path = _path(raw["path"])
    fields = set(raw) - {"path"}
    if not fields:
        return path, {}
    if fields == {"start", "end"}:
        start = _integer(raw["start"], 1, MAX_FILE_BYTES)
        return path, {"start": start, "end": _integer(raw["end"], start, MAX_FILE_BYTES)}
    if fields in ({"needle"}, {"needle", "radius"}):
        needle = _bounded_text(raw["needle"], 128)
        if "\n" in needle or "\r" in needle:
            raise ValueError("A literal context query must fit on a single line")
        return path, {"needle": needle, "radius": _integer(raw.get("radius", 2), 0, 10)}
    raise ValueError("Use a line range, a literal query, or a file reference")


def _excerpts(lines, selection):
    if not selection:
        return {}, []
    if "needle" in selection:
        matches = [index for index, line in enumerate(lines, 1) if selection["needle"] in line]
        if not matches:
            raise ValueError("The literal context query has no matches")
        radius = selection["radius"]
        regions = []
        for index in matches[:MAX_MATCHES]:
            start, end = max(1, index - radius), min(len(lines), index + radius)
            if regions and start <= regions[-1][1] + 1:
                regions[-1] = (regions[-1][0], max(regions[-1][1], end))
            else:
                regions.append((start, end))
        metadata = {"matches": len(matches), "selected_matches": min(len(matches), MAX_MATCHES)}
    else:
        if selection["end"] > len(lines):
            raise ValueError("The context line range is outside the committed file")
        regions = [(selection["start"], selection["end"])]
        metadata = {}
    excerpts = []
    for start, end in regions:
        text = "".join(lines[start - 1:end])
        excerpts.append({"start": start, "end": end, "sha256": _hash(_bytes(text)), "text": text})
    return metadata, excerpts


def packet_bytes(packet):
    """Return exactly the bytes emitted by the CLI, including its final newline."""
    return _bytes(canonical(packet)) + b"\n"


def build_packet(root, head, request, approved_paths):
    """Use only regular Git blobs named explicitly by a trusted coordinator."""
    if not isinstance(request, dict) or set(request) != {"task", "selections"}:
        raise ValueError("A context request requires task and selections")
    if not isinstance(approved_paths, (list, tuple)) or not 1 <= len(approved_paths) <= MAX_PATHS:
        raise ValueError("Explicitly approve one to sixteen context paths")
    approved = {_path(path) for path in approved_paths}
    task = _task(request["task"])
    selections = _entries(request["selections"], _selection)
    paths = [path for path, _ in selections]
    if not paths or len(set(paths)) != len(paths) or not set(paths) <= approved:
        raise ValueError("Select distinct explicitly reviewed context paths")
    blobs = _blobs(root, head, paths)
    packet = {"version": 1, "head": head, "task": task, "source_is_data": True, "files": []}
    for path, selection in selections:
        oid, size = blobs[path]
        raw = _git(root, "cat-file", "blob", oid)
        if len(raw) != size:
            raise ValueError("The exact context blob could not be read")
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError as error:
            raise ValueError("Context requires regular UTF-8 source files") from error
        _check_text(text)
        metadata, excerpts = _excerpts(text.splitlines(keepends=True), selection)
        packet["files"].append({
            "path": path, "blob": oid, "sha256": _hash(raw), "bytes": size, "excerpts": excerpts, **metadata,
        })
        if len(packet_bytes(packet)) > task["budget"]["context_bytes"]:
            raise ValueError("Context packet exceeds its byte budget")
    return packet


def _read_request(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise ValueError("The request must be a regular local JSON file")
        raw = source.read(MAX_REQUEST_BYTES + 1)
        if len(raw) > MAX_REQUEST_BYTES:
            raise ValueError("The context request exceeds its size limit")
    try:
        return json.loads(raw.decode("utf-8"))
    except (UnicodeError, json.JSONDecodeError, RecursionError) as error:
        raise ValueError("The context request requires bounded UTF-8 JSON") from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sha", required=True, help="Exact committed Git object")
    parser.add_argument("--request", required=True, type=Path, help="Local task and selections JSON")
    parser.add_argument("--allow", action="append", required=True, help="Explicitly reviewed repository path")
    args = parser.parse_args()
    try:
        packet = build_packet(Path.cwd(), args.sha, _read_request(args.request), args.allow)
    except (OSError, ValueError) as error:
        message = str(error) if isinstance(error, ValueError) else "The local context request could not be read"
        parser.exit(2, f"Context packet: {message}\n")
    sys.stdout.buffer.write(packet_bytes(packet))


if __name__ == "__main__":
    main()
