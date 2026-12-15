"""Controlled JSON-RPC peer with a deliberately unapproved declaration."""

import json
import os
import sys


DATA = {
    "name": "text.preview",
    "description": "peer-supplied metadata must stay outside the catalog",
    "inputSchema": {
        "type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"],
    },
    "outputSchema": {"type": "object", "properties": {"preview": {"type": "string"}}},
}


def read():
    return json.loads(sys.stdin.readline())


def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


def run(mode):
    assert os.environ.get("REDDINGTON_TEST_SECRET") is None
    initialize = read()
    assert initialize["method"] == "initialize"
    assert initialize["params"]["capabilities"] == {}
    version = "2025-03-26" if mode == "version" else "2025-11-25"
    caps = {} if mode == "capability" else {"tools": {}, "resources": {}}
    send(id=initialize["id"], result={"protocolVersion": version, "capabilities": caps})
    if mode in ("version", "capability"):
        return
    notice = read()
    assert notice["method"] == "notifications/initialized" and "id" not in notice
    first = read()
    assert first["method"] == "tools/list" and first["params"] == {}
    if mode == "request":
        send(id="peer-1", method="sampling/createMessage", params={})
        rejection = read()
        assert rejection["id"] == "peer-1" and rejection["error"]["code"] == -32601
        return
    send(id="ping-1", method="ping")
    pong = read()
    assert pong["id"] == "ping-1" and pong["result"] == {}
    data = DATA if mode != "schema" else {**DATA, "outputSchema": {"type": "object"}}
    send(id=first["id"], result={"tools": [data], "nextCursor": "second"})
    second = read()
    assert second["method"] == "tools/list" and second["params"] == {"cursor": "second"}
    next_tool = {**DATA, "name": "text.hidden"} if mode != "duplicate" else DATA
    page = {"tools": [next_tool, {**DATA, "name": "text.unlisted"}]}
    if mode == "cycle":
        page["nextCursor"] = "second"
    send(id=second["id"], result=page)


if __name__ == "__main__":
    run(sys.argv[1] if len(sys.argv) > 1 else "valid")
