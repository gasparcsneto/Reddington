"""ACP fixture for exercising a real local Git project, not a real harness."""
import json
import os
import subprocess
import sys
from pathlib import Path

cwd_checked = False


def git(*args):
    return subprocess.check_output(["/usr/bin/git", *args], text=True, stderr=subprocess.DEVNULL).strip()


def send(message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


for line in sys.stdin:
    request = json.loads(line)
    method, params, request_id = request.get("method"), request.get("params", {}), request.get("id")
    if method == "initialize":
        send({"id": request_id, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}})
    elif method in ("session/new", "session/load"):
        cwd_checked = Path(params["cwd"]).resolve() == Path.cwd()
        result = {"sessionId": "git-session"} if method == "session/new" else None
        send({"id": request_id, "result": result})
    elif method == "session/prompt":
        text = params["prompt"][0]["text"].splitlines()[-1]
        branch = git("branch", "--show-current")
        original = Path("seed.txt").read_text().strip()
        if text == "WRITE":
            Path("local.txt").write_text("one thread only\n")
            git("add", "local.txt")
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-m", "local change")
        reply = f"cwd-match:{cwd_checked} branch:{branch} seed:{original} edited:{Path('local.txt').exists()} head:{git('rev-parse', 'HEAD')} remote:{bool(git('remote'))}"
        if text == "BREAK":
            parent = Path.cwd().parent
            os.chdir(parent)
            Path("project").rename("previous-project")
            Path("project").symlink_to("/")
        send({"method": "session/update", "params": {"sessionId": params["sessionId"], "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": reply}
        }}})
        send({"id": request_id, "result": {"stopReason": "end_turn"}})
