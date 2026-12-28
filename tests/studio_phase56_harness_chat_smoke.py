"""Coding harnesses in chat threads, against a stand-in harness that speaks ACP.

A thread whose provider is an operator-defined harness runs it once per turn
in the thread's own sandbox: text streams, the harness's requests for leave are
answered by the thread's mode or by a person, a stopped turn leaves nothing
running, and nothing the harness says or is given ends up stored as a secret.

Run as root (`--require-root` fails otherwise) for the half that attacks the
server from inside the harness.
"""

import json
import os
import shutil
import sqlite3
import stat
import subprocess
import sys
import threading
import time
from pathlib import Path
from tempfile import TemporaryDirectory, mkdtemp
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

ROOT = os.geteuid() == 0
KEY = "phase56-harness-key-value-0123456789"
HOST_SECRET = "phase56-host-value-that-must-not-leak"
TOKEN_SHAPED = "sk-" + "x1Y2" * 6
CUT = "[reply cut: it was longer than a chat message holds]"


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (method, path, response.status, status, raw[:500])
        try:
            return json.loads(raw) if raw else None
        except json.JSONDecodeError:
            return raw.decode(errors="replace")


class Turn(threading.Thread):
    """One streamed turn, read in the background so the test can act meanwhile."""

    def __init__(self, base, thread, content):
        super().__init__(daemon=True)
        self.base, self.thread, self.content = base, thread, content
        self.events, self.failure = [], None
        self.start()

    def run(self):
        body = json.dumps({"content": self.content}).encode()
        request = Request(f"{self.base}/api/chat/sessions/{self.thread}/messages/stream", body,
                          {"Content-Type": "application/json", "Accept": "text/event-stream"})
        try:
            with urlopen(request, timeout=90) as response:
                name = None
                for raw in response:
                    line = raw.decode().rstrip("\n")
                    if line.startswith("event:"):
                        name = line[6:].strip()
                    elif line.startswith("data:") and name:
                        self.events.append((name, json.loads(line[5:].strip()), time.monotonic()))
                        name = None
        except Exception as error:  # noqa: BLE001 - reported by the caller
            self.failure = error

    def named(self, name):
        return [data for event, data, _ in list(self.events) if event == name]

    def wait(self, name, count=1, timeout=30):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            found = self.named(name)
            if len(found) >= count:
                return found[count - 1]
            if not self.is_alive() and len(self.named(name)) < count:
                break
            time.sleep(0.02)
        raise AssertionError((name, count, self.failure, [event for event, _, _ in self.events][-12:]))

    def end(self, timeout=60):
        self.join(timeout)
        assert not self.is_alive() and self.failure is None, (self.failure, self.events[-3:])
        errors = self.named("error")
        assert not errors, errors
        return self.named("done")[0]

    def text(self):
        return "".join(data["delta"] for data in self.named("token"))


def turn(base, thread, content):
    """A turn nobody has to answer: returns (stream, done payload, reply text)."""
    stream = Turn(base, thread, content)
    done = stream.end()
    return stream, done, (done["assistant"] or {}).get("content", "")


def failed(base, thread, content):
    stream = Turn(base, thread, content)
    stream.join(60)
    errors = stream.named("error")
    assert len(errors) == 1 and not stream.named("done"), stream.events
    return errors[0]["message"]


def answer(base, thread, stream, allow, count=1):
    card = stream.wait("permission", count)
    state = call(base, f"/api/chat/sessions/{thread}/harness")
    assert state["running"] and [item["request_id"] for item in state["pending"]] == [card["request_id"]], state
    answered = call(base, f"/api/chat/sessions/{thread}/harness/permissions/{card['request_id']}",
                    method="POST", payload={"allow": allow})
    assert answered["delivered"] and answered["allow"] is allow, answered
    return card


def provider(base, provider_id, harness):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "acp", "classification": "standard",
        "locality": "local", "model_id": "harness", "harness": harness, "enabled": True})


def thread(base, provider_id, **extra):
    return call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "direct_model", "provider_id": provider_id, **extra})["id"]


def mode(base, thread_id, value, status=200):
    return call(base, f"/api/chat/sessions/{thread_id}/harness", method="PATCH",
                payload={"permission_mode": value}, status=status)


def running_with(marker):
    found = []
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                if marker in (entry / "cmdline").read_bytes().decode(errors="replace"):
                    found.append(int(entry.name))
            except OSError:
                pass
    return found


def uid_runs(uid):
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                if entry.stat().st_uid == uid:
                    return True
            except OSError:
                pass
    return False


def settle(check, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if check():
            return True
        time.sleep(0.1)
    return check()


def environment(home, harness_file, workspace, **extra):
    saved = {name: os.environ.get(name) for name in (
        "REDDINGTON_HARNESSES", "REDDINGTON_AGENT_WORKSPACE", "REDDINGTON_HARNESS_REQUIRE",
        "REDDINGTON_HARNESS_IDLE_DAYS", "REDDINGTON_JANITOR_SECS", "FAKE_HARNESS_KEY", "PHASE56_HOST_SECRET")}
    values = {"REDDINGTON_HARNESSES": str(harness_file), "REDDINGTON_AGENT_WORKSPACE": str(workspace),
              "FAKE_HARNESS_KEY": KEY, "PHASE56_HOST_SECRET": HOST_SECRET, **extra}
    if not ROOT:
        # Without root there is no user to give a harness: the owner accepts that here.
        values.setdefault("REDDINGTON_HARNESS_REQUIRE", "none")
    for name in saved:
        os.environ.pop(name, None)
    os.environ.update({name: value for name, value in values.items() if value is not None})
    return saved


def restore(saved):
    for name, value in saved.items():
        if value is None:
            os.environ.pop(name, None)
        else:
            os.environ[name] = value


def chat(base, workspace, database, fake):
    listed = call(base, "/api/harnesses")
    by_id = {item["id"]: item for item in listed["harnesses"]}
    assert by_id["fake"]["available"] and not by_id["missing"]["available"], listed
    assert by_id["fake"]["env"] == [{"name": "FAKE_HARNESS_KEY", "status": "SET"}], by_id["fake"]
    assert by_id["short"]["env"] == [{"name": "PHASE56_UNSET", "status": "MISSING ENV"}], by_id["short"]
    # What may run is the operator's: the API shows neither a command nor a value.
    assert str(fake) not in json.dumps(listed) and "command" not in json.dumps(listed) and KEY not in json.dumps(listed)
    assert listed["admitted"] and listed["offered"] in ("none", "user", "namespaces"), listed
    if ROOT:
        assert listed["require"] == "user" and listed["offered"] != "none", listed
    level = listed["offered"]

    for provider_id, harness in (("h-fake", "fake"), ("h-noload", "fake-noload"), ("h-missing", "missing"),
                                 ("h-ghost", "ghost"), ("h-short", "short")):
        provider(base, provider_id, harness)
    # A provider is ready when its harness is defined here and its program is there.
    checks = {name: call(base, f"/api/model-providers/{name}/check", method="POST") for name in ("h-fake", "h-missing", "h-ghost")}
    assert checks["h-fake"]["ok"] and not checks["h-fake"]["issues"], checks["h-fake"]
    assert "not installed" in json.dumps(checks["h-missing"]["issues"]) and not checks["h-missing"]["ok"], checks["h-missing"]
    assert "not defined on this server" in json.dumps(checks["h-ghost"]["issues"]), checks["h-ghost"]

    main = thread(base, "h-fake")
    state = call(base, f"/api/chat/sessions/{main}/harness")
    assert state["harness"] == {"id": "fake", "name": "Fake harness", "available": True}, state
    assert state["permission_mode"] == "manual" and state["thread"] is None and not state["running"], state

    # The first turn starts a session; text arrives while the harness is still writing.
    stream, done, reply = turn(base, main, "hello CONTEXT?")
    assert [event for event, _, _ in stream.events][:3] == ["start", "harness", "session"], stream.events[:4]
    assert stream.named("harness")[0] == {"harness_id": "fake", "name": "Fake harness", "isolation": level,
                                          "permission_mode": "manual", "protocol_seconds": 60}, stream.named("harness")
    assert stream.named("session") == [{"resumed": False}]
    assert reply == "context:no turn 1: you said hello CONTEXT?" == stream.text(), (reply, stream.text())
    stamps = [at for event, _, at in stream.events if event == "token"]
    assert len(stamps) >= 3 and stamps[-1] - stamps[0] > 0.05, stamps
    assert done["assistant"]["provider_id"] == "h-fake" and not done["cancelled"], done

    # The next turn reopens the harness's own session; what it replays is not shown again.
    stream, done, reply = turn(base, main, "again CONTEXT?")
    assert stream.named("session") == [{"resumed": True}], stream.events
    assert reply == "context:no turn 2: you said again CONTEXT?", reply
    assert "REPLAYED" not in json.dumps(stream.events), stream.events
    session_dir = workspace / ".sessions" / main
    assert json.loads((session_dir / ".fake-harness.json").read_text()) == {"sess-1": 2}

    # `manual`: a person answers each request. While it waits, the thread is busy.
    stream = Turn(base, main, "please USE-TOOL")
    card = stream.wait("permission")
    assert card["tool"] == {"id": "t-exec", "title": "Use t-exec", "kind": "execute"}, card
    assert card["options"] == [{"name": "Always allow", "kind": "allow_always"}, {"name": "Allow", "kind": "allow_once"},
                               {"name": "Reject", "kind": "reject_once"}], card
    assert all(set(option) == {"name", "kind"} for option in card["options"]), "option ids stay on the server"
    tool = stream.named("tool")[0]
    assert tool == {"id": "t-exec", "title": "Run the tests now", "kind": "execute", "status": "pending"}, tool
    refused = call(base, f"/api/chat/sessions/{main}/messages", method="POST", status=409, payload={"content": "second"})
    assert "already running" in json.dumps(refused), refused
    mode(base, main, "full_access", status=409)
    call(base, f"/api/chat/sessions/{main}", method="DELETE", status=409)
    call(base, f"/api/sandboxes/{main}", status=409)
    call(base, f"/api/sandboxes/{main}", method="DELETE", status=409)
    call(base, f"/api/chat/sessions/{main}/harness/permissions/perm-99", method="POST", status=404, payload={"allow": True})
    call(base, f"/api/chat/sessions/{main}/harness/permissions/{card['request_id']}", method="POST", status=422,
         payload={"allow": True, "option_id": "always"})
    answer(base, main, stream, True)
    done = stream.end()
    resolved = stream.named("permission_resolved")
    assert resolved == [{"request_id": card["request_id"], "tool_id": "t-exec", "allowed": True, "by": "person"}], resolved
    assert done["assistant"]["content"].startswith("t-exec:once "), done["assistant"]
    assert (session_dir / "made-by-tool.txt").read_text() == "the tool ran\n"
    trace = done["assistant"]["trace_nodes"]
    assert len(trace) == 1 and trace[0]["node_id"] == "t-exec" and trace[0]["kind"] == "harness_tool", trace
    assert trace[0]["status"] == "completed" and trace[0]["label"] == "Run the tests now", trace
    call(base, f"/api/chat/sessions/{main}/harness/permissions/{card['request_id']}", method="POST", status=404,
         payload={"allow": True})
    assert not call(base, f"/api/chat/sessions/{main}/harness")["running"]

    (session_dir / "made-by-tool.txt").unlink()
    stream = Turn(base, main, "USE-TOOL once more")
    answer(base, main, stream, False)
    done = stream.end()
    assert done["assistant"]["content"].startswith("t-exec:no "), done["assistant"]
    assert done["assistant"]["trace_nodes"][0]["status"] == "failed", done["assistant"]
    assert not (session_dir / "made-by-tool.txt").exists()

    # `plan` refuses every request without asking anyone.
    changed = mode(base, main, "plan")
    assert changed["permission_mode"] == "plan" and changed["thread"]["turns"] == 4, changed
    assert "acp_session_id" not in json.dumps(changed), "the harness's session id stays on the server"
    stream, done, reply = turn(base, main, "USE-TOOL in plan")
    assert reply.startswith("t-exec:no ") and not stream.named("permission"), stream.events
    assert stream.named("permission_resolved")[0]["by"] == "mode" and not stream.named("permission_resolved")[0]["allowed"]

    # `auto` lets reading through and asks about running things.
    mode(base, main, "auto")
    stream = Turn(base, main, "READ-FILE then USE-TOOL")
    card = answer(base, main, stream, False)
    done = stream.end()
    assert card["tool"]["id"] == "t-exec" and len(stream.named("permission")) == 1, stream.named("permission")
    assert done["assistant"]["content"].startswith("t-exec:no t-read:once "), done["assistant"]
    assert [item["by"] for item in stream.named("permission_resolved")] == ["person", "mode"]
    assert [item["allowed"] for item in stream.named("permission_resolved")] == [False, True]

    # `full_access` allows what is asked, one call at a time; nothing else of the client is served.
    mode(base, main, "full_access")
    mode(base, main, "root", status=400)
    stream, done, reply = turn(base, main, "USE-TOOL ONLY-ALWAYS ASK-FILE OTHER-SESSION ENV LEAK")
    assert not stream.named("permission"), stream.named("permission")
    assert "t-exec:once " in reply and (session_dir / "made-by-tool.txt").exists(), reply
    # Only a standing grant on offer: nothing is granted.
    assert "t-always:cancelled " in reply and "client-file:refused " in reply, reply
    assert "INJECTED" not in json.dumps(stream.events) and "INJECTED" not in reply
    names = set(reply.split("env:")[1].split(" ")[0].split(","))
    assert {"FAKE_HARNESS_KEY", "HOME", "PATH"} <= names, names
    assert names <= {"FAKE_HARNESS_KEY", "HOME", "PATH", "TMPDIR", "LANG", "PWD", "OLDPWD", "SHLVL", "_"}, names
    # What the harness was given, and what merely looks like a key, never leave it.
    for where in (json.dumps(stream.events), reply):
        assert KEY not in where and HOST_SECRET not in where, where[:400]
    assert "key=[redacted]" in reply and "token=[redacted]" in reply and "task-1" in reply, reply
    assert "\x1b" not in reply and "green task-1" in reply, repr(reply)
    assert TOKEN_SHAPED not in reply

    # Stopping a turn ends the harness; what it wrote until then is kept.
    stream = Turn(base, main, "SLOW work")
    started = stream.wait("start")
    stream.wait("token", 3)
    began = time.monotonic()
    call(base, f"/api/streams/{started['stream_id']}/cancel", method="POST")
    done = stream.end()
    assert done["cancelled"] and time.monotonic() - began < 6, done
    assert done["assistant"]["content"].startswith("tick0 tick1 tick2"), done["assistant"]
    assert settle(lambda: not running_with(str(fake))), running_with(str(fake))
    state = call(base, f"/api/chat/sessions/{main}/harness")
    assert not state["running"] and state["thread"]["last_stop_reason"] == "cancelled", state

    # A harness that dies mid-turn ends the turn; the thread goes on.
    stream, done, reply = turn(base, main, "CRASH now")
    assert reply == "about to crash \n\n[the harness stopped: the harness exited before the turn ended]", reply
    assert stream.named("notice")[-1]["message"].startswith("[the harness stopped"), stream.named("notice")
    stream, done, reply = turn(base, main, "still there?")
    assert reply.endswith("you said still there?") and stream.named("session") == [{"resumed": True}], reply

    # A reply longer than a message holds is cut, and says so.
    stream, done, reply = turn(base, main, "BIG answer")
    assert len(reply.encode()) <= 16_384 and reply.endswith(CUT) and reply.startswith("0123456789"), (len(reply), reply[-80:])

    # Whatever a turn leaves behind dies with it (a user of its own is what makes that certain).
    stream, done, reply = turn(base, main, "SPAWN a child")
    row = next(item for item in call(base, "/api/sandboxes")["sandboxes"] if item["session_key"] == main)
    assert row.get("run_id") is None and row["level"] == level and row["bytes"] > 0, row
    if level != "none":
        assert settle(lambda: not uid_runs(row["uid"])), "a process of the thread's user survived its turn"
        assert session_dir.stat().st_uid == row["uid"] and stat.S_IMODE(session_dir.stat().st_mode) == 0o700
    listing = call(base, f"/api/sandboxes/{main}?path=.")
    assert "made-by-tool.txt" in [entry["name"] for entry in listing["listing"]["entries"]], listing

    # A turn has a time limit of its harness's own.
    limited = thread(base, "h-short")
    mode(base, limited, "full_access")
    began = time.monotonic()
    stream, done, reply = turn(base, limited, "SLOW forever")
    assert 9 < time.monotonic() - began < 20, time.monotonic() - began
    assert reply.endswith("[the harness stopped: the turn reached this harness's time limit]"), reply[-120:]
    assert not done["cancelled"] and reply.startswith("tick0 "), reply[:40]

    # A harness that cannot reopen sessions gets the thread's text each time.
    plain = thread(base, "h-noload", system_prompt="Answer briefly.")
    turn(base, plain, "one CONTEXT?")
    stream, done, reply = turn(base, plain, "two CONTEXT?")
    assert reply == "context:yes turn 1: you said two CONTEXT?", reply
    assert stream.named("session") == [{"resumed": False}]
    assert "does not reopen sessions" in stream.named("notice")[0]["message"], stream.named("notice")

    # A fork is a new thread: its own sandbox, its own harness session, the text as context.
    first = call(base, f"/api/chat/sessions/{main}")["messages"][1]["id"]
    forked = call(base, f"/api/chat/sessions/{main}/fork", method="POST", status=201,
                  payload={"from_message_id": first})["id"]
    stream, done, reply = turn(base, forked, "forked CONTEXT?")
    assert reply == "context:yes turn 1: you said forked CONTEXT?" and stream.named("session") == [{"resumed": False}], reply
    assert (workspace / ".sessions" / forked).is_dir() and not (workspace / ".sessions" / forked / "made-by-tool.txt").exists()

    # A harness the server does not define, or whose program is missing, runs nothing.
    assert "not installed on this server" in failed(base, thread(base, "h-missing"), "hi")
    ghost = thread(base, "h-ghost")
    assert "is not defined on this server" in failed(base, ghost, "hi")
    assert call(base, f"/api/chat/sessions/{ghost}/harness")["harness"] is None
    mode(base, ghost, "auto", status=400)
    mode(base, thread(base, "llama-local"), "auto", status=400)
    # Moving a thread to another harness keeps its mode and forgets the earlier session.
    call(base, f"/api/chat/sessions/{main}", method="PATCH", payload={"provider_id": "h-noload"})
    stream, done, reply = turn(base, main, "moved CONTEXT?")
    assert reply.startswith("context:yes ") and stream.named("harness")[0]["permission_mode"] == "full_access", reply
    # Without a stream there is nobody to answer the harness: the reply says so.
    plain_reply = call(base, f"/api/chat/sessions/{plain}/messages", method="POST", payload={"content": "no stream"})
    assert "streaming endpoint" in json.dumps(plain_reply), plain_reply

    audit = call(base, "/api/audit?limit=50")
    assert any(event["summary"] == "Harness permission mode set to plan" and event["entity_id"] == main
               for event in audit["events"]), audit

    # Deleting the thread removes its sandbox and what it remembered of the harness.
    call(base, f"/api/chat/sessions/{main}", method="DELETE", status=204)
    assert not session_dir.exists()
    assert main not in [item["session_key"] for item in call(base, "/api/sandboxes")["sandboxes"]]
    with sqlite3.connect(database) as connection:
        version = connection.execute("PRAGMA user_version").fetchone()[0]
        assert version == 73
        kept = [row[0] for row in connection.execute("SELECT session_id FROM chat_harness_sessions")]
        assert main not in kept and forked in kept, kept
        columns = {row[1] for row in connection.execute("PRAGMA table_info(chat_harness_sessions)")}
        assert columns == {"session_id", "harness_id", "acp_session_id", "permission_mode", "turns",
                           "last_stop_reason", "created_ms", "updated_ms"}, columns
    return forked, level


def attack(base, workspace, database, harness_file, victim, server_pid):
    """From inside its sandbox the harness reaches neither the server nor another thread."""
    secret = workspace / ".sessions" / victim / ".fake-harness.json"
    assert secret.exists()
    attacker = thread(base, "h-fake")
    mode(base, attacker, "full_access")
    targets = [str(database), str(harness_file), str(secret), f"/proc/{server_pid}/environ"]
    stream, done, reply = turn(base, attacker, "ATTACK " + " ".join(targets))
    row = next(item for item in call(base, "/api/sandboxes")["sandboxes"] if item["session_key"] == attacker)
    assert f"uid:{row['uid']} " in reply and row["uid"] >= 10_000, (reply, row)
    for target in targets:
        assert f"{target}=denied" in reply, reply
    assert HOST_SECRET not in reply and KEY not in reply
    other = next(item for item in call(base, "/api/sandboxes")["sandboxes"] if item["session_key"] == victim)
    assert other["uid"] != row["uid"], (other, row)


def janitor(binary, tmp, harness_file, workspace):
    """A thread's sandbox goes with its thread, or after the harness idle time; the run rule does not apply."""
    database = tmp / "janitor.db"
    saved = environment(tmp, harness_file, workspace, REDDINGTON_JANITOR_SECS="1", REDDINGTON_HARNESS_IDLE_DAYS="3")
    try:
        with launch(binary, database) as base:
            provider(base, "h-fake", "fake")
            kept, idle, orphan = (thread(base, "h-fake") for _ in range(3))
            for item in (kept, idle, orphan):
                turn(base, item, "hello")
                assert (workspace / ".sessions" / item).is_dir()
            day = 86_400_000
            now = int(time.time() * 1000)
            with sqlite3.connect(database, timeout=10) as connection:
                # Two days unused: past the idle time of runs, within the one of threads.
                connection.execute("UPDATE agent_sandboxes SET last_used_ms=? WHERE session_key=?", (now - 2 * day, kept))
                connection.execute("UPDATE agent_sandboxes SET last_used_ms=? WHERE session_key=?", (now - 4 * day, idle))
                # A thread that history retention removed leaves no row to delete it by.
                connection.execute("DELETE FROM chat_messages WHERE session_id=?", (orphan,))
                connection.execute("DELETE FROM chat_sessions WHERE id=?", (orphan,))
            assert settle(lambda: not (workspace / ".sessions" / idle).exists()
                          and not (workspace / ".sessions" / orphan).exists(), timeout=15)
            time.sleep(2.5)
            assert (workspace / ".sessions" / kept).is_dir(), "a thread's sandbox was removed by the idle rule of runs"
            keys = [item["session_key"] for item in call(base, "/api/sandboxes")["sandboxes"]]
            assert keys == [kept], keys
            with sqlite3.connect(database, timeout=10) as connection:
                left = [row[0] for row in connection.execute("SELECT session_id FROM chat_harness_sessions ORDER BY 1")]
            assert left == sorted([kept, idle]), left
            # The idle thread is still a thread: its next turn starts over in a new sandbox.
            stream, done, reply = turn(base, idle, "back CONTEXT?")
            assert reply == "context:yes turn 1: you said back CONTEXT?", reply
            assert "could not reopen" in stream.named("notice")[0]["message"], stream.named("notice")
    finally:
        restore(saved)


def refusals(binary, tmp, harness_file, workspace):
    """What the operator did not set up does not run, and a bad harness file stops the start."""
    if not ROOT:
        # The default asks for a user per thread, which only a root server can give.
        saved = environment(tmp, harness_file, workspace, REDDINGTON_HARNESS_REQUIRE=None)
        try:
            with launch(binary, tmp / "floor.db") as base:
                listed = call(base, "/api/harnesses")
                assert listed["require"] == "user" and listed["offered"] == "none" and not listed["admitted"], listed
                provider(base, "h-fake", "fake")
                message = failed(base, thread(base, "h-fake"), "hi")
                assert "sandbox isolation `user`" in message and "REDDINGTON_HARNESS_REQUIRE" in message, message
                assert not (workspace / ".sessions").exists() or not any(
                    path.is_dir() for path in (workspace / ".sessions").iterdir()), "a refused turn made a sandbox"
        finally:
            restore(saved)
    saved = environment(tmp, harness_file, workspace, REDDINGTON_AGENT_WORKSPACE=None)
    try:
        with launch(binary, tmp / "noworkspace.db") as base:
            provider(base, "h-fake", "fake")
            assert "agent workspace is not configured" in failed(base, thread(base, "h-fake"), "hi")
    finally:
        restore(saved)
    for name, text, expected in (
        ("secret.json", json.dumps({"harnesses": [{"id": "x", "name": "X", "command": ["/bin/x", "api_key=abcdefgh"]}]}),
         "looks like a secret"),
        ("value.json", json.dumps({"harnesses": [{"id": "x", "name": "X", "command": ["/bin/x"], "env": {"A": "b"}}]}),
         "REDDINGTON_HARNESSES"),
        ("relative.json", json.dumps({"harnesses": [{"id": "x", "name": "X", "command": ["bin/x"]}]}),
         "absolute path"),
        ("hermes.json", json.dumps({"harnesses": [{"id": "hermes_acp", "name": "X", "command": ["/bin/x"]}]}),
         "reserved"),
    ):
        bad = tmp / name
        bad.write_text(text)
        result = subprocess.run([str(binary)], capture_output=True, text=True, timeout=20, env={
            **os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(tmp / f"{name}.db"),
            "REDDINGTON_HARNESSES": str(bad)})
        assert result.returncode != 0 and expected in result.stderr, (name, result.returncode, result.stderr[-300:])
        assert "abcdefgh" not in result.stderr, result.stderr


def main():
    if "--require-root" in sys.argv:
        assert ROOT, "the adversarial half needs root"
    binary = test_binary()
    # As root the harness runs as another user, with a /tmp of its own: what it must
    # reach (its program) and must not (the database) lives outside /tmp.
    holder = Path(mkdtemp(prefix="reddington-p56-", dir="/var/lib")) if ROOT else None
    with TemporaryDirectory() as scratch:
        tmp = holder or Path(scratch)
        try:
            tmp.chmod(0o755)
            workspace = tmp / "workspace"
            workspace.mkdir()
            program = tmp / "bin"
            program.mkdir()
            program.chmod(0o755)
            fake = program / "fake_acp_harness.py"
            shutil.copy(Path(__file__).with_name("fake_acp_harness.py"), fake)
            fake.chmod(0o755)
            python = "/usr/bin/python3" if Path("/usr/bin/python3").exists() else sys.executable
            harness_file = tmp / "harnesses.json"
            harness_file.write_text(json.dumps({"harnesses": [
                {"id": "fake", "name": "Fake harness", "command": [python, str(fake)], "env": ["FAKE_HARNESS_KEY"],
                 "turn_seconds": 60},
                {"id": "fake-noload", "name": "No reload", "command": [python, str(fake), "--no-load"]},
                {"id": "short", "name": "Short turns", "command": [python, str(fake)], "env": ["PHASE56_UNSET"],
                 "turn_seconds": 10},
                {"id": "missing", "name": "Not installed", "command": ["/opt/phase56/not-installed"]},
            ]}))
            harness_file.chmod(0o600)
            database = tmp / "studio.db"
            saved = environment(tmp, harness_file, workspace)
            try:
                with launch(binary, database, include_pid=True) as (base, server_pid):
                    victim, level = chat(base, workspace, database, fake)
                    if ROOT:
                        assert level != "none", "a root server offers a user per thread"
                        attack(base, workspace, database, harness_file, victim, server_pid)
                for path in (database, database.with_name(database.name + "-wal")):
                    if path.exists():
                        stored = path.read_bytes()
                        assert KEY.encode() not in stored and TOKEN_SHAPED.encode() not in stored, path
                        assert str(fake).encode() not in stored, "a harness command reached the database"
            finally:
                restore(saved)
            for name in ("janitor-workspace", "refused-workspace"):
                (tmp / name).mkdir()
            janitor(binary, tmp, harness_file, tmp / "janitor-workspace")
            refusals(binary, tmp, harness_file, tmp / "refused-workspace")
        finally:
            if holder:
                shutil.rmtree(holder, ignore_errors=True)
    print(json.dumps({"studio_phase56_harness_chat": "passed", "root": ROOT}))


if __name__ == "__main__":
    main()
