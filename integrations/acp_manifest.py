"""Verify the operator-approved Hermes ACP runtime bundle before mounting it."""

import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat

from integrations.acp_broker import Rejected, validate_policy
from integrations.acp_supervision import Unavailable
from integrations.stdio import ProtocolError, parse_json

HERMES_COMMIT = "0d1146454c1f98757ec420f14ab480c29dc8367e"
LLAMA_SHA = "2a2ab1d9ecea4243ae026c3bf196bf0b90d9bc79cae0e4437690d781703641bb"
WEIGHTS_SHA = "2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d"
CHAT_TEMPLATE = "872be49dbb638044ad01b60388f48d469ff2980e5f0dccdc22ec907db54d0788"
ROOTS = {"hermes", "python", "venv", "model"}
REQUIRED = {"hermes/acp_adapter/entry.py", "python/bin/python3.14", "venv/bin/python",
            "venv/pyvenv.cfg", "model/llama-server", "model/model.gguf"}
HEXSHA = re.compile(r"[0-9a-f]{64}")
MANIFEST_BYTES = 8 * 1024 * 1024
BUNDLE_BYTES = 4 * 1024 * 1024 * 1024
MAX_FILES = 65_536


@dataclass(frozen=True)
class Bundle:
    root: Path
    policy: dict
    digest: str


def inventory_path(name):
    entry = PurePosixPath(name)
    return (len(entry.parts) >= 2 and entry.parts[0] in ROOTS
            and entry.as_posix() == name and ".." not in entry.parts
            and "\\" not in name and "\x00" not in name)


def read_manifest(path, approved):
    if not HEXSHA.fullmatch(approved):
        raise Unavailable("manifest_digest")
    try:
        if not stat.S_ISREG(path.lstat().st_mode):
            raise Unavailable("manifest_invalid")
        with path.open("rb") as file:
            raw = file.read(MANIFEST_BYTES + 1)
        if len(raw) > MANIFEST_BYTES or hashlib.sha256(raw).hexdigest() != approved:
            raise Unavailable("manifest_digest")
        manifest = parse_json(raw)
        if (not isinstance(manifest, dict)
                or manifest.keys() != {"version", "hermes_commit", "model_policy", "files"}
                or type(manifest["version"]) is not int or manifest["version"] != 1
                or manifest["hermes_commit"] != HERMES_COMMIT):
            raise Unavailable("manifest_invalid")
        policy = validate_policy(manifest["model_policy"])
        if (policy["build_info"] != "b7966-8872ad212"
                or policy["template_sha256"] != CHAT_TEMPLATE or policy["context_tokens"] != 4096):
            raise Unavailable("manifest_peer_unqualified")
        files = manifest["files"]
        if (not isinstance(files, dict) or len(files) > MAX_FILES or not REQUIRED <= files.keys()
                or files["model/llama-server"] != LLAMA_SHA or files["model/model.gguf"] != WEIGHTS_SHA
                or any(not inventory_path(name) or not isinstance(digest, str) or not HEXSHA.fullmatch(digest)
                       for name, digest in files.items())):
            raise Unavailable("manifest_invalid")
    except (OSError, ProtocolError, Rejected, TypeError):
        raise Unavailable("manifest_invalid") from None
    return policy, files


def walk_error(error):
    raise error


def trusted(info, device):
    return (info.st_dev == device and info.st_uid in (0, os.geteuid())
            and not info.st_mode & 0o7022)


def verify_files(root, expected):
    if not root.is_absolute() or root.resolve(strict=True) != root:
        raise Unavailable("bundle_path")
    if not os.statvfs(root).f_flag & os.ST_RDONLY:
        raise Unavailable("bundle_writable")
    if {item.name for item in root.iterdir()} != ROOTS:
        raise Unavailable("bundle_layout")
    root_stat = root.lstat()
    seen = set()
    total = 0
    entries = 0
    for base, folders, names in os.walk(root, onerror=walk_error):
        folder = Path(base)
        if not trusted(folder.lstat(), root_stat.st_dev) or not os.statvfs(folder).f_flag & os.ST_RDONLY:
            raise Unavailable("bundle_writable")
        entries += len(folders) + len(names)
        if entries > MAX_FILES:
            raise Unavailable("bundle_size")
        for item in folders:
            if not stat.S_ISDIR((folder / item).lstat().st_mode):
                raise Unavailable("bundle_layout")
        for name in names:
            file = folder / name
            relative = file.relative_to(root).as_posix()
            info = file.lstat()
            if (relative not in expected or not stat.S_ISREG(info.st_mode)
                    or not trusted(info, root_stat.st_dev) or not os.statvfs(file).f_flag & os.ST_RDONLY):
                raise Unavailable("bundle_inventory")
            total += info.st_size
            if total > BUNDLE_BYTES:
                raise Unavailable("bundle_size")
            with file.open("rb") as handle:
                if hashlib.file_digest(handle, "sha256").hexdigest() != expected[relative]:
                    raise Unavailable("bundle_digest")
            seen.add(relative)
    if seen != expected.keys():
        raise Unavailable("bundle_inventory")
    for name in ("python/bin/python3.14", "venv/bin/python", "model/llama-server"):
        if not os.access(root / name, os.X_OK):
            raise Unavailable("bundle_layout")
    with (root / "venv/pyvenv.cfg").open("rb") as file:
        settings = file.read(4097)
    if len(settings) > 4096:
        raise Unavailable("bundle_python")
    rows = [line.strip() for line in settings.decode("utf-8").splitlines()]
    if ([row for row in rows if row.partition("=")[0].strip() == "home"]
            != [f"home = {root / 'python/bin'}"]
            or [row for row in rows if row.partition("=")[0].strip() == "include-system-site-packages"]
            != ["include-system-site-packages = false"]):
        raise Unavailable("bundle_python")


def load_bundle(root, path, approved):
    policy, files = read_manifest(path, approved)
    try:
        verify_files(root, files)
    except Unavailable:
        raise
    except (OSError, ValueError, RuntimeError):
        raise Unavailable("bundle_unavailable") from None
    return Bundle(root, policy, approved)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--approved-sha256", required=True)
    parser.add_argument("--bundle", type=Path, help="Also verify the actual read-only bundle")
    args = parser.parse_args()
    scope = "sealed_bundle" if args.bundle is not None else "manifest_only"
    try:
        if args.bundle is None:
            read_manifest(args.manifest, args.approved_sha256)
        else:
            load_bundle(args.bundle, args.manifest, args.approved_sha256)
    except Unavailable as error:
        print(json.dumps({"scope": scope, "status": "unavailable", "code": str(error)}))
        return 1
    print(json.dumps({"scope": scope, "status": "passed", "manifest_sha256": args.approved_sha256}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
