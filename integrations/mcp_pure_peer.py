"""Bundled test peer for one side-effect-free MCP preview call."""

import json
import sys

from mcp_pure_contract import DESCRIPTOR, TOOL, validate_arguments


def receive():
    line = sys.stdin.buffer.readline(65_537)
    if not line or len(line) > 65_536 or not line.endswith(b"\n"):
        raise ValueError("incomplete MCP fixture message")
    message = json.loads(line)
    if message.get("jsonrpc") != "2.0":
        raise ValueError("invalid MCP fixture message")
    return message


def reply(identifier, result):
    message = {"jsonrpc": "2.0", "id": identifier, "result": result}
    print(json.dumps(message), flush=True)


def main():
    initialize = receive()
    if initialize.get("method") != "initialize":
        raise ValueError("unexpected MCP initialization")
    reply(initialize["id"], {
        "protocolVersion": "2025-11-25",
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "reddington-preview-fixture", "version": "1"},
    })
    if receive().get("method") != "notifications/initialized":
        raise ValueError("expected MCP initialization notification")
    listing = receive()
    if listing.get("method") != "tools/list":
        raise ValueError("fixture requires discovery")
    reply(listing["id"], {"tools": [DESCRIPTOR]})

    call = receive()
    params = call.get("params", {})
    if call.get("method") != "tools/call" or params.get("name") != TOOL:
        raise ValueError("unexpected MCP fixture call")
    arguments = params.get("arguments")
    validate_arguments(arguments)
    text, limit = arguments["text"], arguments["limit"]
    result = {"preview": text[:limit], "truncated": len(text) > limit}
    reply(call["id"], {
        "content": [{"type": "text", "text": json.dumps(result)}],
        "structuredContent": result,
    })


if __name__ == "__main__":
    main()
