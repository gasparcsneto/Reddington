"""Record static per-file review privately and emit only aggregate evidence."""

import argparse
import ast
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

from rades.hermes_rebuild import SIGNALS, valid_member

TEST_PARTS = {"test", "tests", "testdata", "testing", "fixture", "fixtures", "regression"}
DEMO_SEQUENCE = re.compile(rb"012345|123456|234567|987654|abcdef")
CREDENTIAL_FIELD = re.compile(rb"KEY|TOKEN|PASS|SECRET|COOKIE|CRED")


def python_context(path, data):
    if path.suffix != ".py":
        return (), ()
    try:
        tree = ast.parse(data)
    except (ValueError, SyntaxError):
        return (), ()
    nodes = tuple(ast.walk(tree))
    docs = [ast.get_docstring(node, clean=False) or "" for node in nodes
            if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef))]
    strings = [node.value.encode("utf-8", errors="replace") for node in nodes
               if isinstance(node, ast.Constant) and isinstance(node.value, str)]
    return docs, strings


def has_parseable_pem(data, strings):
    for content in (data.replace(b"\\r", b"\r").replace(b"\\n", b"\n"), *strings):
        for match in SIGNALS["private_key_header"].finditer(content):
            label = match.group()[len(b"-----BEGIN "):-5]
            end = b"-----END " + label + b"-----"
            remaining = content[match.end():match.end() + 20_000]
            body, terminator, _ = remaining.partition(end)
            value = b"".join(body.split())
            if not terminator or not re.fullmatch(rb"[A-Za-z0-9+/]{24,}={0,2}", value):
                continue
            pem = b"\n".join((match.group(), value, end, b""))
            check = subprocess.run(["/usr/bin/openssl", "pkey", "-inform", "PEM", "-noout", "-passin", "pass:"],
                                   input=pem, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                   timeout=3, check=False)
            if check.returncode == 0 or b"ENCRYPTED" in label:
                return True
    return False


def classifications(path, data, signals):
    is_test = any(part.casefold() in TEST_PARTS or part.startswith(("test_", "conftest.")) for part in path.parts)
    docs, strings = python_context(path, data)
    found = Counter()
    if "sensitive_filename" in signals:
        assignments = re.findall(rb"^\s*([A-Z][A-Z0-9_]*)\s*=(.*)$", data, re.M)
        safe = (path.name.endswith(".example") and assignments and all(not CREDENTIAL_FIELD.search(key)
                and re.fullmatch(rb"[-+]?\d+(?:\.\d+)?|true|false", value.strip(b" \t\r\"'"))
                for key, value in assignments))
        found["numeric_dotenv_template" if safe else "manual_context_required"] += 1
    if "private_key_header" in signals:
        if has_parseable_pem(data, strings):
            found["manual_context_required"] += 1
        else:
            found["test_pem_marker" if is_test else "non_parseable_pem_marker"] += 1
    if "token_shape" in signals:
        for match in SIGNALS["token_shape"].finditer(data):
            value = match.group().lower()
            before = data[max(match.start() - 1, 0):match.start()]
            if is_test:
                kind = "test_token_literal"
            elif re.fullmatch(rb"[A-Za-z0-9_-]", before):
                kind = "embedded_nonstandalone_shape"
            elif b"your-" in value or DEMO_SEQUENCE.search(value):
                kind = "number_sequence_or_placeholder_example"
            elif any(match.group().decode() in doc for doc in docs):
                kind = "documentation_literal"
            else:
                kind = "manual_context_required"
            found[kind] += 1
    return found


def triage(candidate, output):
    evidence = json.loads((candidate / "evidence.json").read_bytes())
    review = json.loads((candidate / "private-signal-review.json").read_bytes())
    manifest = (candidate / "manifest.json").read_bytes()
    signal_bytes = json.dumps(review, sort_keys=True, separators=(",", ":")).encode()
    manifest_sha = hashlib.sha256(manifest).hexdigest()
    signals_sha = hashlib.sha256(signal_bytes).hexdigest()
    if manifest_sha != evidence["manifest_sha256"] or signals_sha != evidence["signals_sha256"]:
        raise ValueError("triage evidence digest mismatch")
    files = json.loads(manifest)["files"]
    rows = []
    counts = Counter()
    for name, entry in sorted(review.items()):
        relative = valid_member(name)
        path = candidate / "bundle" / relative
        if path.resolve(strict=True) != path or not path.is_file():
            raise ValueError("unexpected triage input")
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != entry["sha256"] or files[name] != entry["sha256"]:
            raise ValueError("triage input digest mismatch")
        found = classifications(relative, data, entry["signals"])
        if not found:
            found["manual_context_required"] += 1
        counts.update(found.keys())
        rows.append({"path": name, "sha256": entry["sha256"], "decisions": found})
    with output.open("x", encoding="utf-8") as file:
        json.dump(rows, file, sort_keys=True)
    return {"profile": evidence["profile"], "manifest_sha256": manifest_sha, "signals_sha256": signals_sha,
            "reviewed_files": len(rows), "unresolved_files": counts["manual_context_required"],
            "classification_file_counts": counts}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("private_output", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    try:
        print(json.dumps(triage(args.candidate.resolve(strict=True), args.private_output), sort_keys=True))
    except Exception as error:
        parser.exit(1, f"triage unavailable: {type(error).__name__}\n")


if __name__ == "__main__":
    main()
