"""An MCP stdio fixture with a same-group child that does not honor TERM."""
import fcntl
import json
import os
import signal
import sys
import time
from pathlib import Path

marker = Path(sys.argv[1])
mode = sys.argv[2] if len(sys.argv) > 2 else "prompt"
if mode == "unread":
    fcntl.fcntl(sys.stdin.fileno(), fcntl.F_SETPIPE_SZ, 4096)
read_end, write_end = os.pipe()
child = os.fork()
if child == 0:
    os.close(read_end)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    # Not an MCP participant; keep no protocol pipe open.
    for fd in (0, 1, 2):
        os.close(fd)
    os.write(write_end, b"1")
    os.close(write_end)
    time.sleep(60)
    os._exit(0)
os.close(write_end)
assert os.read(read_end, 1) == b"1"
os.close(read_end)
def identity(pid):
    start = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()[19]
    return f"{pid}:{start}"


with marker.open("a") as out:
    out.write(f"{identity(os.getpid())} {identity(child)}\n")
if mode == "stubborn":
    signal.signal(signal.SIGTERM, signal.SIG_IGN)

for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method == "initialize":
        result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                  "serverInfo": {"name": "group test", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "report", "description": "Test fixture", "inputSchema": {"type": "object"}}]}
    elif method == "tools/call":
        if mode == "timeout":
            time.sleep(60)
        result = {"structuredContent": {"completed": True}, "content": [{"type": "text", "text": "complete"}]}
    else:
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
    if mode == "unread" and method == "initialize":
        time.sleep(60)
