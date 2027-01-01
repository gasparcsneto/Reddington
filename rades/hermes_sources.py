"""Check the public source lock and an optional offline artifact cache."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
from urllib.parse import unquote, urlsplit

NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*\Z")
VERSION = re.compile(r"[A-Za-z0-9][A-Za-z0-9.!+_-]*\Z")
SHA256 = re.compile(r"[a-f0-9]{64}\Z")


def canonical_name(name):
    if not isinstance(name, str) or not NAME.fullmatch(name):
        raise ValueError("invalid distribution name")
    return re.sub(r"[-_.]+", "-", name).lower()


def wheel_index(evidence):
    rows = {}
    for package in evidence["venv_packages"]:
        name = canonical_name(package["name"])
        if name in rows or not VERSION.fullmatch(package["version"]):
            raise ValueError("duplicate distribution or invalid version")
        if not SHA256.fullmatch(package["public_wheel_verification"]["sha256"]):
            raise ValueError("invalid wheel digest")
        rows[name] = package
    if not rows or not SHA256.fullmatch(evidence["manifest_sha256"]):
        raise ValueError("missing inventory or invalid manifest digest")
    if not SHA256.fullmatch(evidence["archive_sha256"]):
        raise ValueError("invalid archive digest")
    return rows

FILENAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+!-]{0,239}\Z")
PUBLIC_HOST = {
    "hermes-source": ("codeload.github.com", "/NousResearch/hermes-agent/tar.gz/"),
    "cpython": ("github.com", "/astral-sh/python-build-standalone/releases/download/"),
    "llama-cpp": ("github.com", "/ggml-org/llama.cpp/releases/download/"),
    "gguf": ("huggingface.co", "/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/"),
}


def expected_sources(evidence, source_evidence):
    provenance = evidence["provenance"]
    runtime = evidence["public_runtime_comparison"]
    return {
        **{f"wheel-{name}": (
            package["public_wheel_verification"]["sha256"], package["public_wheel_verification"]["bytes"]
        ) for name, package in wheel_index(evidence).items()},
        "hermes-source": (source_evidence["hermes_archive_sha256"], None),
        "cpython": (runtime["cpython"]["asset_sha256"], runtime["cpython"]["asset_bytes"]),
        "llama-cpp": (runtime["llama_cpp"]["release_asset_sha256"], runtime["llama_cpp"]["release_asset_bytes"]),
        "gguf": (provenance["weights"]["published_blob_sha256"], provenance["weights"]["bytes"]),
    }


def validate(lock, evidence, source_evidence):
    if lock["version"] != 1 or any(
        lock[key] != evidence[key] for key in ("manifest_sha256", "archive_sha256")
    ):
        raise ValueError("lock does not bind the reviewed bundle")
    expected = expected_sources(evidence, source_evidence)
    seen, filenames = set(), set()
    for record in lock["sources"]:
        key, name = record["id"], record["filename"]
        content = record["sha256"]
        if key in seen or key not in expected or not SHA256.fullmatch(content):
            raise ValueError("invalid or duplicate origin")
        if not FILENAME.fullmatch(name) or name in filenames:
            raise ValueError("invalid or duplicate artifact filename")
        if (content, record["bytes"]) != expected[key]:
            raise ValueError("origin differs from reviewed evidence")
        host, prefix = PUBLIC_HOST.get(key, ("files.pythonhosted.org", "/packages/"))
        url = urlsplit(record["url"])
        if (
            url.scheme != "https" or url.netloc != host or not url.path.startswith(prefix)
            or url.query or url.fragment or "\\" in unquote(url.path)
            or any(part in {".", ".."} for part in unquote(url.path).split("/"))
        ):
            raise ValueError("origin is outside the pinned public source")
        if key == "hermes-source":
            revision = evidence["provenance"]["hermes"]["manifest_commit"]
            if url.path != prefix + revision or source_evidence["hermes_sha"] != revision:
                raise ValueError("Hermes source URL does not bind the reviewed revision")
        elif unquote(url.path.rsplit("/", 1)[-1]) != name:
            raise ValueError("artifact URL and cache filename differ")
        if key == "gguf" and not url.path.startswith(prefix + evidence["provenance"]["weights"]["revision"] + "/"):
            raise ValueError("weight URL does not bind the reviewed revision")
        seen.add(key)
        filenames.add(name)
    if seen != expected.keys():
        raise ValueError("source lock does not cover reviewed artifacts")


def verify_cache(lock, cache):
    cache = cache.resolve(strict=True)
    for record in lock["sources"]:
        file = cache / record["filename"]
        if file.resolve() != file or not file.is_file():
            raise ValueError(f"artifact missing or unexpected file type: {record['id']}")
        flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
        with os.fdopen(os.open(file, flags), "rb") as stream:
            info = os.fstat(stream.fileno())
            size = record["bytes"]
            if not stat.S_ISREG(info.st_mode) or (size is not None and info.st_size != size) or (
                hashlib.file_digest(stream, "sha256").hexdigest() != record["sha256"]
            ):
                raise ValueError(f"artifact verification failed: {record['id']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lock", type=Path)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("source_evidence", type=Path)
    parser.add_argument("--cache", type=Path)
    args = parser.parse_args()
    lock, evidence, source_evidence = (
        json.loads(path.read_bytes()) for path in (args.lock, args.evidence, args.source_evidence)
    )
    validate(lock, evidence, source_evidence)
    if args.cache is not None:
        verify_cache(lock, args.cache)
    print(json.dumps({"locked": len(lock["sources"]), "cache_verified": args.cache is not None}))


if __name__ == "__main__":
    main()
