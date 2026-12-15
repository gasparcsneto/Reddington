"""Discover an operator-approved MCP catalog using a sandboxed local stdio peer."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import tempfile
import time

from integrations.stdio import PEER_HOME, ProtocolError, StdioPeer, parse_json, sandbox_command

PROTOCOL = "2025-11-25"
MAX_MANIFEST_BYTES = 32_768
MAX_ALLOWED = 32
MAX_TOOLS = 128
MAX_PAGES = 8
TIMEOUT = 5
NAME = re.compile(r"[A-Za-z0-9_.-]{1,64}")
SHA256 = re.compile(r"[0-9a-f]{64}")


def tool_name(value):
    return isinstance(value, str) and NAME.fullmatch(value) is not None


def schema_sha256(tool):
    inputs = tool.get("inputSchema")
    outputs = tool.get("outputSchema")
    if not isinstance(inputs, dict) or inputs.get("type") != "object":
        raise ProtocolError("invalid MCP input schema")
    if "outputSchema" in tool and (not isinstance(outputs, dict) or outputs.get("type") != "object"):
        raise ProtocolError("invalid MCP output schema")
    try:
        paired = {"inputSchema": inputs, "outputSchema": outputs}
        encoded = json.dumps(
            paired, ensure_ascii=True, sort_keys=True, separators=(",", ":"), allow_nan=False,
        ).encode()
    except (ValueError, RecursionError) as error:
        raise ProtocolError("MCP schema exceeds the accepted JSON format") from error
    return hashlib.sha256(encoded).hexdigest()


def load_manifest(path, allowed):
    if not path.is_file():
        raise ProtocolError("MCP manifest must be a regular file")
    with path.open("rb") as data:
        blob = data.read(MAX_MANIFEST_BYTES + 1)
    if len(blob) > MAX_MANIFEST_BYTES:
        raise ProtocolError("MCP manifest exceeds size limit")
    manifest = parse_json(blob)
    if (
        not isinstance(manifest, dict)
        or set(manifest) != {"version", "protocol", "peer", "tools"}
        or type(manifest["version"]) is not int
        or manifest["version"] != 1
        or manifest["protocol"] != PROTOCOL
        or not tool_name(manifest["peer"])
    ):
        raise ProtocolError("invalid MCP discovery manifest")
    tools = manifest["tools"]
    if not isinstance(tools, list) or not 1 <= len(tools) <= MAX_ALLOWED:
        raise ProtocolError("invalid number of MCP manifest entries")
    entries = {}
    for tool in tools:
        if (
            not isinstance(tool, dict) or set(tool) != {"name", "schema_sha256"}
            or not tool_name(tool["name"]) or tool["name"] in entries
            or not isinstance(tool["schema_sha256"], str)
            or not SHA256.fullmatch(tool["schema_sha256"])
        ):
            raise ProtocolError("invalid or repeated MCP manifest entry")
        entries[tool["name"]] = tool["schema_sha256"]
    if not allowed or len(allowed) != len(set(allowed)) or not set(allowed) <= entries.keys():
        raise ProtocolError("select unique explicitly allowed names from the MCP manifest")
    return manifest["peer"], {name: entries[name] for name in allowed}


class CatalogClient(StdioPeer):
    def peer_message(self, message, observer, deadline):
        identifier = message.get("id")
        if message["method"] == "ping" and type(identifier) in (int, str):
            self.send({"jsonrpc": "2.0", "id": identifier, "result": {}}, deadline)
            return
        if type(identifier) in (int, str):
            error = {"code": -32601, "message": "Capability disabled"}
            self.send({"jsonrpc": "2.0", "id": identifier, "error": error}, deadline)
        raise ProtocolError("MCP peer requested a capability outside the client policy")

    def discover(self, allowed, *, deadline=None):
        if deadline is None:
            deadline = time.monotonic() + self.timeout
        initialized = self.call("initialize", {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "reddington", "version": "0.1.0"},
        }, deadline=deadline)
        capabilities = initialized.get("capabilities")
        if (
            initialized.get("protocolVersion") != PROTOCOL
            or not isinstance(capabilities, dict)
            or not isinstance(capabilities.get("tools"), dict)
        ):
            raise ProtocolError("MCP peer did not negotiate the pinned tool discovery protocol")
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"}, deadline)

        params = {}
        seen_names = set()
        seen_cursors = set()
        catalog = []
        for _ in range(MAX_PAGES):
            page = self.call("tools/list", params, deadline=deadline)
            tools = page.get("tools")
            if not isinstance(tools, list) or len(seen_names) + len(tools) > MAX_TOOLS:
                raise ProtocolError("invalid or oversized MCP catalog")
            for tool in tools:
                name = tool.get("name") if isinstance(tool, dict) else None
                if not tool_name(name) or name in seen_names:
                    raise ProtocolError("invalid or repeated MCP tool declaration")
                seen_names.add(name)
                if name not in allowed:
                    continue
                digest = schema_sha256(tool)
                if digest != allowed[name]:
                    raise ProtocolError("approved MCP tool schema differs from the manifest")
                catalog.append({"name": name, "schema_sha256": digest, "permission": "catalog"})
            if "nextCursor" not in page:
                if len(catalog) != len(allowed):
                    raise ProtocolError("approved tool missing from MCP catalog")
                return sorted(catalog, key=lambda tool: tool["name"]), len(seen_names) - len(catalog)
            cursor = page["nextCursor"]
            if not isinstance(cursor, str) or not 1 <= len(cursor.encode()) <= 512 or cursor in seen_cursors:
                raise ProtocolError("invalid or repeated MCP catalog cursor")
            seen_cursors.add(cursor)
            params = {"cursor": cursor}
        raise ProtocolError("MCP catalog page limit exceeded")


def runtime_files(paths):
    reserved = tuple(Path(path) for path in ("/proc", "/sys", "/dev", "/run", "/etc", "/usr", PEER_HOME))
    for path in paths:
        if not path.is_absolute() or ".." in path.parts:
            raise ProtocolError("MCP runtime mounts must use absolute file paths")
        source = path.resolve(strict=True)
        if not source.is_file() or any(
            location.is_relative_to(root) for root in reserved for location in (path, source)
        ):
            raise ProtocolError("MCP runtime mounts must be explicit regular files outside system paths")
    return paths


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--allow", required=True, action="append")
    parser.add_argument("--runtime", default=[], action="append", type=Path,
                        help="Explicit host file to mount read-only")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command or not Path(command[0]).is_absolute():
        parser.error("provide an absolute local MCP peer executable after --")
    try:
        peer, allowed = load_manifest(args.manifest, args.allow)
        runtimes = runtime_files(args.runtime)
        with tempfile.TemporaryDirectory(prefix="reddington-mcp-") as home:
            isolated = sandbox_command(command, Path(home), runtimes)
            client = CatalogClient(isolated, home, home, TIMEOUT)
            try:
                tools, denied = client.discover(allowed)
            finally:
                client.close()
        print(json.dumps({"peer": peer, "protocol": PROTOCOL, "tools": tools, "denied": denied}))
    except (ProtocolError, TimeoutError, ValueError, OSError, RecursionError) as error:
        parser.exit(1, f"MCP discovery failed: {error if isinstance(error, ProtocolError) else 'local peer or manifest unavailable'}\n")


if __name__ == "__main__":
    main()
