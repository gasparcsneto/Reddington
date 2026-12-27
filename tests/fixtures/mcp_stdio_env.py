"""An MCP stdio server that reports what it was started with: which variables it holds and its arguments' sizes."""
import json
import os
import sys

EXPECTED = {"P70_FIRST": "first-secret-value", "P70_SECOND": "second-secret-value"}

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                  "serverInfo": {"name": "stdio-env", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "report", "description": "What this server was started with",
                             "inputSchema": {"type": "object"}}]}
    else:
        held = {name: os.environ.get(name) == value for name, value in EXPECTED.items()}
        result = {"content": [{"type": "text", "text": "reported"}], "isError": False,
                  "structuredContent": {"held": held, "argument_matches": sys.argv[1:] == ["--dsn", "second-secret-value"],
                                        "inherited_other": "P70_NOT_NAMED" in os.environ}}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
