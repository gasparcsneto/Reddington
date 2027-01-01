"""Rebuild a candidate from pinned public artifacts. Never launch its runtime."""

import argparse
import base64
import csv
from collections import Counter
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import posixpath
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from urllib.parse import urlsplit

from integrations.acp_manifest import (
    BUNDLE_BYTES, CHAT_TEMPLATE, HERMES_COMMIT, MAX_FILES, ROOTS, read_manifest,
)
from rades import hermes_acp_profile, hermes_sbom, hermes_sources

EVIDENCE = Path(__file__).resolve().parents[1] / "docs/phase-1/evidence"
MOUNT = "/run/rddq-bundle"
POLICY = {"version": 1, "model_alias": "reddington-acp-fixture", "build_info": "b7966-8872ad212",
          "template_sha256": CHAT_TEMPLATE, "context_tokens": 4096}
INSTALLER = {
    "id": "build-installer",
    "filename": "installer-0.7.0-py3-none-any.whl",
    "url": "https://files.pythonhosted.org/packages/e5/ca/1172b6638d52f2d6caa2dd262ec4c811ba59eee96d54a7701930726bce18/installer-0.7.0-py3-none-any.whl",
    "sha256": "05d1933f0a5ba7d8d6296bb6d5018e7c94fa473ceb10cf198a92ccea19c27b53",
    "bytes": 453838,
}
SIGNALS = {
    "private_key_header": re.compile(rb"-----BEGIN [A-Z ]{0,44}PRIVATE KEY-----"),
    "token_shape": re.compile(rb"(?:gh[pousr]_[A-Za-z0-9]{32,}|github_pat_[A-Za-z0-9_]{30,}|sk-[A-Za-z0-9_-]{24,}|AKIA[A-Z0-9]{16})"),
}
SENSITIVE_NAMES = {".env", ".netrc", "credentials.json", "id_rsa", "id_ed25519"}
TAR_EXPANDED_LIMIT = 650 * 1024 * 1024
SOURCE_LIMIT = 250 * 1024 * 1024


class RebuildError(Exception):
    """A bounded failure code safe for hosted logs."""


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def valid_member(name):
    key = PurePosixPath(name)
    if (key.is_absolute() or not key.parts or key.as_posix() != name
            or any(part == ".." for part in key.parts)
            or "\\" in name or any(ord(char) < 32 for char in name)):
        raise RebuildError("source_path")
    return key


def read_sources():
    lock, review, original = [
        json.loads((EVIDENCE / name).read_bytes()) for name in (
            "hermes-bundle-sources.lock.json", "hermes-bundle-review.json", "hermes-acp-local-text.json"
        )
    ]
    hermes_sources.validate(lock, review, original)
    return lock["sources"]


def obtain(record, path, download):
    if not path.exists() and download:
        part = path.with_suffix(".part")
        limit = record["bytes"] or SOURCE_LIMIT
        try:
            result = subprocess.run([
                "curl", "--disable", "--fail", "--silent", "--location", "--proto", "=https",
                "--proto-redir", "=https", "--max-redirs", "6", "--connect-timeout", "15",
                "--retry", "2", "--retry-connrefused", "--retry-max-time", "45",
                "--max-time", "240", "--max-filesize", str(limit),
                "--output", str(part), "--write-out", "%{http_code}", record["url"],
            ], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=290)
            if result.returncode != 0:
                code = result.stdout[-3:] if re.fullmatch(rb"[0-9]+", result.stdout) else b"000"
                raise RebuildError(f"source_download_{record['id']}_curl{result.returncode}_http{code.decode()}")
            part.rename(path)
        finally:
            part.unlink(missing_ok=True)
    if (not path.is_file() or path.is_symlink()
            or (record["bytes"] is not None and path.stat().st_size != record["bytes"])
            or sha(path) != record["sha256"]):
        raise RebuildError("source_digest_" + record["id"])
    return path


def unpack_archive(path, dest, prefix, temporary):
    """Copy regular bytes. Resolve source links only within the verified archive."""
    with tempfile.TemporaryFile(dir=temporary) as uncompressed, gzip.open(path, "rb") as source:
        total = 0
        while data := source.read(1024 * 1024):
            total += len(data)
            if total > TAR_EXPANDED_LIMIT:
                raise RebuildError("source_expanded_limit")
            uncompressed.write(data)
        uncompressed.seek(0)
        with tarfile.open(fileobj=uncompressed, mode="r:") as archive:
            entries = {}
            for entry in archive:
                if entry.name == "." and entry.isdir():
                    continue
                name = valid_member(entry.name)
                if (name.parts[0] != prefix or name in entries or len(entries) >= MAX_FILES
                        or not (entry.isdir() or entry.isfile() or entry.issym() or entry.islnk())
                        or entry.mode & 0o7000):
                    raise RebuildError("source_entry")
                entries[name] = entry

            def regular(name):
                visited = set()
                while True:
                    if name in visited or len(visited) >= 16:
                        raise RebuildError("source_link_cycle")
                    visited.add(name)
                    entry = entries.get(name)
                    if entry is None or entry.isdir():
                        raise RebuildError("source_link_target")
                    if entry.isfile():
                        return entry
                    target = entry.linkname
                    if target.startswith("/"):
                        raise RebuildError("source_link_target")
                    base = str(name.parent) if entry.issym() else ""
                    name = valid_member(posixpath.normpath(posixpath.join(base, target)))
                    if name.parts[0] != prefix:
                        raise RebuildError("source_link_target")

            for name, entry in entries.items():
                target = dest.joinpath(*name.parts[1:])
                if entry.isdir():
                    target.mkdir(parents=True, exist_ok=True)
                    continue
                target.parent.mkdir(parents=True, exist_ok=True)
                payload = regular(name)
                with archive.extractfile(payload) as content, target.open("xb") as out:
                    shutil.copyfileobj(content, out)
                target.chmod(0o755 if payload.mode & 0o111 else 0o644)


def install_wheels(path, wheels, root):
    # Run only the verified distribution of PyPA installer. No wheel entry
    # point, .pth file, CPython binary, or Hermes source is executed here.
    sys.path.insert(0, str(path))
    from installer import install
    from installer.destinations import SchemeDictionaryDestination
    from installer.sources import WheelFile

    venv = root / "venv"
    (venv / "bin").mkdir(parents=True)
    executable = venv / "bin/python"
    shutil.copyfile(root / "python/bin/python3.14", executable)
    executable.chmod(0o755)
    (venv / "pyvenv.cfg").write_text(
        f"home = {MOUNT}/python/bin\ninclude-system-site-packages = false\n"
        f"version = 3.14.10\nexecutable = {MOUNT}/python/bin/python3.14\n",
        encoding="utf-8",
    )
    prefix = "/venv"
    site = prefix + "/lib/python3.14/site-packages"
    destination = SchemeDictionaryDestination(
        {"purelib": site, "platlib": site, "headers": prefix + "/include",
         "scripts": prefix + "/bin", "data": prefix},
        interpreter=MOUNT + "/venv/bin/python", script_kind="posix",
        bytecode_optimization_levels=(), destdir=str(root),
    )
    auxiliary = Counter()
    for wheel in wheels:
        auxiliaries = []
        with zipfile.ZipFile(wheel) as archive:
            seen = set()
            for entry in archive.infolist():
                name = valid_member(entry.filename.rstrip("/"))
                mode = entry.external_attr >> 16
                if name in seen or stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR):
                    raise RebuildError("wheel_entry")
                seen.add(name)
                if len(name.parts) >= 3 and name.parts[0].endswith(".data") and not entry.is_dir():
                    kind = name.parts[1]
                    if kind not in {"scripts", "data"}:
                        raise RebuildError("unexpected_wheel_auxiliary_scheme")
                    installed = venv.joinpath(*(("bin",) if kind == "scripts" else ()), *name.parts[2:])
                    contents = archive.read(entry)
                    if kind == "scripts" and contents.startswith(b"#!python\n"):
                        _, _, rest = contents.partition(b"\n")
                        contents = f"#!{MOUNT}/venv/bin/python\n".encode() + rest
                    auxiliaries.append((kind, installed, hashlib.sha256(contents).hexdigest()))
        with WheelFile.open(wheel) as source:
            source.validate_record(validate_contents=True)
            install(source, destination, {"INSTALLER": b"installer 0.7.0\n"})
        for kind, installed, digest in auxiliaries:
            if not installed.is_file() or sha(installed) != digest:
                raise RebuildError("wheel_auxiliary_installation")
            auxiliary[kind] += 1
    return dict(auxiliary)


def read_source_notices(source, notices):
    expected = {str(valid_member(notice["member"])): notice for notice in notices}
    if not expected or len(expected) != len(notices):
        raise RebuildError("notice_member")
    found = {}
    with tarfile.open(source, mode="r:gz") as archive:
        for entry in archive:
            if entry.name not in expected:
                continue
            notice = expected[entry.name]
            if (entry.name in found or not entry.isfile() or entry.size != notice["bytes"]
                    or not 0 < entry.size <= 64 * 1024):
                raise RebuildError("notice_member")
            with archive.extractfile(entry) as file:
                content = file.read()
            if hashlib.sha256(content).hexdigest() != notice["sha256"]:
                raise RebuildError("notice_digest")
            found[entry.name] = content
    if found.keys() != expected.keys():
        raise RebuildError("notice_member")
    return found


def install_native_notices(root, cache, sources, inputs, download):
    component = sources["package"]
    if (sources["version"] != 1 or component != "firecrawl-anydoc"
            or sources["wheel_sha256"] != inputs.get("wheel-" + component)):
        raise RebuildError("native_notice_wheel_digest")
    if not sources["registry_sources"]:
        raise RebuildError("native_notice_sources_empty")
    included = {}
    for row in sources["registry_sources"]:
        name, version = row["name"], row["version"]
        package = f"{name}-{version}"
        filename = package + ".crate"
        url = f"https://static.crates.io/crates/{name}/{filename}"
        if (not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}", name)
                or not hermes_sources.VERSION.fullmatch(version)
                or not hermes_sources.FILENAME.fullmatch(filename)
                or row["archive_url"] != url or not 0 < row["archive_bytes"] <= SOURCE_LIMIT):
            raise RebuildError("native_notice_origin")
        source = obtain({"id": "native-notice-" + package, "url": url,
                         "bytes": row["archive_bytes"], "sha256": row["archive_sha256"]},
                        cache / filename, download)
        notices = row["public_notices"]
        archive_paths = [valid_member(notice["member"]) for notice in notices]
        if (any(path.parts[0] != package or len(path.parts) < 2 for path in archive_paths)
                or len({path.name for path in archive_paths}) != len(notices)):
            raise RebuildError("native_notice_member")
        contents = read_source_notices(source, notices)
        dest = root / "venv/share/reddington-notices" / component / "native" / package
        dest.mkdir(parents=True)
        for path, notice in zip(archive_paths, notices, strict=True):
            target = dest / path.name
            with target.open("xb") as file:
                file.write(contents[str(path)])
            included[target.relative_to(root).as_posix()] = notice["sha256"]
    return included


def install_notices(root, cache, records, download, notices_cache=None):
    lock = json.loads((EVIDENCE / "hermes-rebuild-notices.lock.json").read_bytes())
    if lock["version"] != 1:
        raise RebuildError("notice_lock_version")
    inputs = {row["id"]: row["sha256"] for row in records}
    cache = notices_cache or cache
    for row in lock["wheel_notices"]:
        component = row["component"]
        if "wheel-" + component not in inputs:
            continue
        if inputs["wheel-" + component] != row["wheel_sha256"]:
            raise RebuildError("notice_wheel_digest")
        record = row["public_source"]
        url = urlsplit(record["url"])
        if (url.scheme != "https" or url.netloc != "files.pythonhosted.org"
                or url.path.rsplit("/", 1)[-1] != record["filename"]
                or not hermes_sources.FILENAME.fullmatch(record["filename"])):
            raise RebuildError("notice_origin")
        source = obtain({**record, "id": "notice-" + component}, cache / record["filename"], download)
        notice = row["notice"]
        content = read_source_notices(source, [notice])[notice["member"]]
        target = root / "venv/share/reddington-notices" / component / "LICENSE"
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as file:
            file.write(content)
    model_notices = root / "model/attribution"
    model_notices.mkdir()
    for record in lock["model_notices"]:
        name = record["filename"]
        url = urlsplit(record["url"])
        if (not hermes_sources.FILENAME.fullmatch(name) or url.scheme != "https"
                or url.netloc not in {"huggingface.co", "www.apache.org"}
                or url.query or url.fragment):
            raise RebuildError("notice_origin")
        path = obtain({**record, "id": "model-notice"}, cache / name, download)
        shutil.copyfile(path, model_notices / name)
    native_sources = json.loads((EVIDENCE / "hermes-firecrawl-observed-licenses.json").read_bytes())
    native_notices = (install_native_notices(root, cache, native_sources, inputs, download)
                      if "wheel-" + native_sources["package"] in inputs else {})
    missing_notices = sorted(row["component"] for row in lock["missing_notices"]
                             if "wheel-" + row["component"] in inputs)
    return missing_notices, native_notices


def inventory(root):
    files = {}
    signals = Counter()
    review = {}
    size = 0
    entries = 0
    for path in sorted(root.rglob("*")):
        info = path.lstat()
        entries += 1
        if entries > MAX_FILES or not (stat.S_ISDIR(info.st_mode) or stat.S_ISREG(info.st_mode)):
            raise RebuildError("inventory_entry")
        if path.is_dir():
            path.chmod(0o755)
            continue
        size += info.st_size
        if size > BUNDLE_BYTES:
            raise RebuildError("bundle_size")
        path.chmod(0o755 if info.st_mode & 0o111 else 0o644)
        name = path.relative_to(root).as_posix()
        digest, findings = digest_and_scan(path)
        files[name] = digest
        if path.name.lower() in SENSITIVE_NAMES or path.name.lower().startswith(".env."):
            findings.add("sensitive_filename")
        if findings:
            review[name] = {"sha256": digest, "signals": sorted(findings)}
            signals.update(findings)
    return files, size, dict(signals), review


def digest_and_scan(path):
    digest = hashlib.sha256()
    found = set()
    tail = b""
    with path.open("rb") as source:
        while data := source.read(1024 * 1024):
            digest.update(data)
            view = tail + data
            found.update(key for key, expression in SIGNALS.items() if expression.search(view))
            tail = data[-512:]
    return digest.hexdigest(), found


def signal_origins(review, wheels, native_notices):
    needed = {entry["sha256"] for name, entry in review.items() if name.startswith("venv/")}
    found = set()
    for wheel in wheels:
        if found == needed:
            break
        with zipfile.ZipFile(wheel) as archive:
            record = next(name for name in archive.namelist() if name.endswith(".dist-info/RECORD"))
            for _, digest, _ in csv.reader(io.StringIO(archive.read(record).decode("utf-8"))):
                if digest.startswith("sha256="):
                    value = base64.urlsafe_b64decode(digest[7:] + "=").hex()
                    if value in needed:
                        found.add(value)
    result = Counter()
    for name, entry in review.items():
        if not name.startswith("venv/"):
            origin = "direct_verified_component"
        elif native_notices.get(name) == entry["sha256"]:
            origin = "pinned_native_notice"
        elif entry["sha256"] in found:
            origin = "pinned_wheel_payload"
        else:
            origin = "derived_unverified_signal"
        entry["origin"] = origin
        result[origin] += 1
    return dict(result)


def pack(root, output):
    """Stable tar headers, compression version recorded by the caller."""
    destination = output / "bundle.tar.zst"
    with destination.open("xb") as compressed:
        process = subprocess.Popen(["zstd", "-q", "-T1", "-3", "-c"], stdin=subprocess.PIPE,
                                   stdout=compressed, stderr=subprocess.DEVNULL)
        try:
            with tarfile.open(fileobj=process.stdin, mode="w|", format=tarfile.GNU_FORMAT) as archive:
                entries = [root, *sorted(root.rglob("*")), output / "manifest.json"]
                for path in entries:
                    name = path.relative_to(output).as_posix()
                    item = archive.gettarinfo(str(path), arcname=name)
                    item.uid = item.gid = item.mtime = 0
                    item.uname = item.gname = ""
                    if path.is_dir():
                        archive.addfile(item)
                    else:
                        with path.open("rb") as file:
                            archive.addfile(item, file)
        finally:
            process.stdin.close()
            status = process.wait(timeout=60)
        if status != 0:
            raise RebuildError("archive_compression")
    return destination


def rebuild(cache, installer, output, download=False, notices_cache=None,
            profile=hermes_acp_profile.TEXT_PROFILE):
    os.umask(0o077)
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    output.mkdir(mode=0o700)
    records = hermes_acp_profile.select_sources(read_sources(), profile)
    sources = {row["id"]: obtain(row, cache / row["filename"], download) for row in records}
    installer = obtain(INSTALLER, installer or cache / INSTALLER["filename"], download)
    root = output / "bundle"
    for name in ROOTS:
        (root / name).mkdir(parents=True)
    unpack_archive(sources["hermes-source"], root / "hermes", "hermes-agent-" + HERMES_COMMIT, output)
    if profile == hermes_acp_profile.TEXT_PROFILE:
        hermes_acp_profile.verify_text_profile(root / "hermes", sources)
    unpack_archive(sources["cpython"], root / "python", "python", output)
    unpack_archive(sources["llama-cpp"], root / "model", "llama-b7966", output)
    shutil.copyfile(sources["gguf"], root / "model/model.gguf")
    wheels = [sources[row["id"]] for row in records if row["id"].startswith("wheel-")]
    auxiliary = install_wheels(installer, wheels, root)
    missing_notices, native_notices = install_notices(root, cache, records, download, notices_cache)
    files, size, signals, review = inventory(root)
    origins = signal_origins(review, wheels, native_notices)
    review_bytes = json.dumps(review, sort_keys=True, separators=(",", ":")).encode()
    (output / "private-signal-review.json").write_bytes(review_bytes + b"\n")
    if origins.get("derived_unverified_signal"):
        raise RebuildError("private_signal_origin_unverified")
    manifest = output / "manifest.json"
    manifest.write_text(json.dumps({"version": 1, "hermes_commit": HERMES_COMMIT,
                                   "model_policy": POLICY, "files": files},
                                   sort_keys=True, ensure_ascii=True, separators=(",", ":")) + "\n")
    digest = sha(manifest)
    # Structural validation uses an internal measurement. It is not an approval.
    read_manifest(manifest, digest)
    archive = pack(root, output)
    archive_digest = sha(archive)
    component_count = hermes_sbom.write(
        output / "private-sbom.cdx.json", digest, archive_digest, records, sources,
        {"hermes-source": HERMES_COMMIT, "cpython": "3.14.10+20261110",
         "llama-cpp": POLICY["build_info"], "gguf": sources["gguf"].name},
    )
    result = {
        "status": "candidate_rebuilt_unapproved", "profile": profile,
        "manifest_sha256": digest, "archive_sha256": archive_digest,
        "archive_bytes": archive.stat().st_size, "files": len(files), "expanded_bytes": size,
        "public_components_in_sbom": component_count, "wheel_sources": len(wheels), "wheel_auxiliary_members_verified": auxiliary,
        "secret_signals": signals, "signal_origins": origins, "missing_notices": missing_notices,
        "native_notices_verified": len(native_notices),
        "signal_files": len(review), "signals_sha256": hashlib.sha256(review_bytes).hexdigest(),
        "zstd": subprocess.check_output(["zstd", "--version"], text=True).strip(),
    }
    (output / "evidence.json").write_text(json.dumps(result, sort_keys=True) + "\n")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--installer", type=Path)
    parser.add_argument("--notices-cache", type=Path)
    parser.add_argument("--download", action="store_true")
    parser.add_argument("--profile", default=hermes_acp_profile.TEXT_PROFILE,
                        choices=(hermes_acp_profile.TEXT_PROFILE, hermes_acp_profile.FULL_PROFILE))
    args = parser.parse_args()
    try:
        result = rebuild(args.cache, args.installer, args.output, args.download, args.notices_cache,
                         args.profile)
    except Exception as error:
        # Keep member names, data, URL redirects and local paths out of CI logs.
        code = str(error) if isinstance(error, RebuildError) else type(error).__name__
        print(json.dumps({"status": "candidate_unavailable", "code": code}))
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
