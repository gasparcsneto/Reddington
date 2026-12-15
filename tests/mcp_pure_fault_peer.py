"""Controlled malformed-result, schema-drift and timeout scenarios."""

from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from integrations.mcp_pure_contract import DESCRIPTOR
from mcp_catalog_peer import read, send


def main(mode):
    opening = read()
    send(id=opening["id"], result={"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}})
    assert read()["method"] == "notifications/initialized"
    listing = read()
    descriptor = DESCRIPTOR
    if mode == "drift":
        descriptor = {**DESCRIPTOR, "outputSchema": {"type": "object"}}
    send(id=listing["id"], result={"tools": [descriptor]})
    if mode == "drift":
        assert not sys.stdin.readline()
        return
    request = read()
    assert request["method"] == "tools/call"
    if mode == "stall":
        time.sleep(10)
        return
    if mode == "error":
        send(id=request["id"], result={"isError": True, "content": [{"type": "text", "text": "private"}]})
        return
    structured = {"preview": "ok", "truncated": mode == "metadata"}
    if mode == "invalid":
        structured["unexpected"] = "private"
    send(id=request["id"], result={
        "structuredContent": structured,
        "content": [{"type": "text", "text": "peer metadata must not be forwarded"}],
    })


if __name__ == "__main__":
    main(sys.argv[1])
