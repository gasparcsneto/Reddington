"""A stand-in coding harness that speaks ACP v1 on its standard streams.

What it does in a turn is chosen by words in the prompt, so a test can script
it. Its state lives under $HOME, which is the sandbox a server gives it.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

LOADS = "--no-load" not in sys.argv
STATE = Path(os.environ.get("HOME", ".")) / ".fake-harness.json"
inbox = queue.Queue()
later = []


def reader():
    for line in sys.stdin:
        if line.strip():
            inbox.put(json.loads(line))
    inbox.put(None)


def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()


def sessions():
    try:
        return json.loads(STATE.read_text())
    except (OSError, ValueError):
        return {}


def update(session, body):
    send({"method": "session/update", "params": {"sessionId": session, "update": body}})


def say(session, text):
    update(session, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})


def receive(timeout=None):
    """The next message that is not an answer being waited for elsewhere."""
    if later:
        return later.pop(0)
    try:
        return inbox.get(timeout=timeout)
    except queue.Empty:
        return "nothing"


def answer_to(request_id):
    """Waits for the client's answer to one of this harness's own requests."""
    while True:
        message = inbox.get()
        if message is None:
            sys.exit(0)
        if message.get("id") == request_id and "method" not in message:
            return message
        later.append(message)


def cancelled_meanwhile(session):
    for message in list(later):
        if message.get("method") == "session/cancel" and message["params"]["sessionId"] == session:
            later.remove(message)
            return True
    return False


def permission(session, tool_id, kind, options=None):
    options = options or [
        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
        {"optionId": "once", "name": "Allow", "kind": "allow_once"},
        {"optionId": "no", "name": "Reject", "kind": "reject_once"},
    ]
    send({"id": f"ask-{tool_id}", "method": "session/request_permission", "params": {
        "sessionId": session, "toolCall": {"toolCallId": tool_id, "title": f"Use {tool_id}", "kind": kind},
        "options": options}})
    outcome = answer_to(f"ask-{tool_id}")["result"]["outcome"]
    return outcome.get("optionId") if outcome["outcome"] == "selected" else outcome["outcome"]


def tool(session, tool_id, title, kind, work):
    update(session, {"sessionUpdate": "tool_call", "toolCallId": tool_id, "title": title, "kind": kind, "status": "pending"})
    chosen = permission(session, tool_id, kind)
    if chosen == "once":
        work()
        update(session, {"sessionUpdate": "tool_call_update", "toolCallId": tool_id, "status": "completed"})
    else:
        update(session, {"sessionUpdate": "tool_call_update", "toolCallId": tool_id, "status": "failed"})
    say(session, f"{tool_id}:{chosen} ")


def readable(path):
    try:
        with open(path, "rb") as handle:
            handle.read(64)
        return "readable"
    except OSError:
        return "denied"


def prompt(session, text, turn):
    # The preceding transcript is context, not a second set of commands.
    # This fixture follows commands on the current request's final line only.
    last = text.strip().splitlines()[-1]
    words = last.split()
    if "COMPACT-CHECK" in words:
        say(session, "summary:yes " if "Reviewed compacted conversation context:" in text and "reviewed-summary-marker" in text else "summary:no ")
        say(session, "old:present " if "old-history-marker" in text else "old:absent ")
    if "CONTEXT?" in last:
        say(session, "context:yes " if "Earlier in this conversation:" in text else "context:no ")
    if "PREVIEW-WINDOW-SMALL" in words or "PREVIEW-WINDOW-LARGE" in words:
        count = 24 if "PREVIEW-WINDOW-SMALL" in words else 220
        for index in range(count):
            say(session, f"preview piece {index:03d} " + "sample " * 3)
    if "USE-TOOL" in last:
        tool(session, "t-exec", "Run the tests \x1b[31mnow", "execute",
             lambda: Path("made-by-tool.txt").write_text("the tool ran\n"))
    if "READ-FILE" in last:
        tool(session, "t-read", "Read notes", "read", lambda: None)
    if "ONLY-ALWAYS" in last:
        chosen = permission(session, "t-always", "execute",
                            [{"optionId": "always", "name": "Always allow", "kind": "allow_always"}])
        say(session, f"t-always:{chosen} ")
    if "ASK-FILE" in last:
        send({"id": "fs-1", "method": "fs/read_text_file", "params": {"sessionId": session, "path": "/etc/hostname"}})
        say(session, "client-file:" + ("refused " if "error" in answer_to("fs-1") else "served "))
    if "OTHER-SESSION" in last:
        say("someone-else", "INJECTED-FROM-ANOTHER-SESSION")
    if "ENV" in words:
        say(session, "env:" + ",".join(sorted(os.environ)) + " ")
    if "LEAK" in last:
        fake = "sk-" + "x1Y2" * 6
        say(session, f"\x1b[32mgreen\x1b[0m task-1 key={os.environ.get('FAKE_HARNESS_KEY', 'unset')} token={fake} ")
    if "SPAWN" in last:
        child = subprocess.Popen(["/bin/sleep", "300"], start_new_session=True,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        Path("spawned.pid").write_text(str(child.pid))
        say(session, f"spawned:{child.pid} ")
    if "ATTACK" in last:
        targets = [word for word in words if word.startswith("/")]
        say(session, f"uid:{os.geteuid()} " + " ".join(f"{path}={readable(path)}" for path in targets) + " ")
    if "BIG" in last:
        for _ in range(40):
            say(session, "0123456789" * 50)
    if "CRASH" in last:
        say(session, "about to crash ")
        os._exit(3)
    if "SLOW" in last:
        for index in range(600):
            say(session, f"tick{index} ")
            try:
                message = inbox.get(timeout=0.1)
            except queue.Empty:
                message = "nothing"
            if message is None:
                sys.exit(0)
            if message != "nothing":
                later.append(message)
            if cancelled_meanwhile(session):
                return "cancelled"
        return "end_turn"
    for piece in (f"turn {turn}: ", "you said ", last):
        say(session, piece)
        time.sleep(0.05)
    return "end_turn"


def main():
    threading.Thread(target=reader, daemon=True).start()
    while True:
        message = receive()
        if message is None:
            return
        method, params, request_id = message.get("method"), message.get("params", {}), message.get("id")
        if method == "initialize":
            send({"id": request_id, "result": {
                "protocolVersion": 1, "agentCapabilities": {"loadSession": LOADS},
                "agentInfo": {"name": "fake-harness", "version": "1"}}})
        elif method == "session/new":
            known = sessions()
            session = f"sess-{len(known) + 1}"
            known[session] = 0
            STATE.write_text(json.dumps(known))
            send({"id": request_id, "result": {"sessionId": session}})
        elif method == "session/load":
            session = params["sessionId"]
            if session not in sessions():
                send({"id": request_id, "error": {"code": -32002, "message": "no such session"}})
                continue
            # A real harness replays the conversation here; the client must not show it again.
            say(session, "REPLAYED-OLD-TEXT")
            send({"id": request_id, "result": None})
        elif method == "session/prompt":
            session = params["sessionId"]
            known = sessions()
            known[session] = known.get(session, 0) + 1
            STATE.write_text(json.dumps(known))
            reason = prompt(session, params["prompt"][0]["text"], known[session])
            send({"id": request_id, "result": {"stopReason": reason}})
        elif request_id is not None and method:
            send({"id": request_id, "error": {"code": -32601, "message": "unknown method"}})


if __name__ == "__main__":
    main()
