"""ACP stand-in: hang once at a chosen transport boundary, then recover."""
import fcntl
import json
import sys
import time
from pathlib import Path

mode = sys.argv[1]
marker = Path.home() / "stalled-once"
stall = not marker.exists()
marker.touch()
if stall and mode == "startup":
    time.sleep(60)
    sys.exit(0)
if stall and mode == "write":
    fcntl.fcntl(sys.stdin.fileno(), fcntl.F_SETPIPE_SZ, 4096)


def send(body):
    print(json.dumps({"jsonrpc": "2.0", **body}), flush=True)


for raw in sys.stdin:
    message = json.loads(raw)
    method = message.get("method")
    if method == "initialize":
        send({"id": message["id"], "result": {"protocolVersion": 1}})
    elif method == "session/new":
        send({"id": message["id"], "result": {"sessionId": "session-one"}})
        if stall and mode == "write":
            # Do not consume even the first byte of the large prompt.
            time.sleep(60)
            sys.exit(0)
    elif method == "session/prompt":
        send({"method": "session/update", "params": {
            "sessionId": "session-one", "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "Recovered successfully."}
            }}})
        send({"id": message["id"], "result": {"stopReason": "end_turn"}})
