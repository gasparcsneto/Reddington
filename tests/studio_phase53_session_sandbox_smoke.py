"""Agent sandboxes per run: separate folders for every server, and, as root,
separate Linux users that cannot reach the database, the server or each other.

Run as root (`--require-root` fails otherwise) for the adversarial half.
"""

import json
import os
import re
import sqlite3
import stat
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

HOST_SECRET = "phase53-host-value-that-must-not-leak"
ROOT = os.geteuid() == 0
# Filled in before each run: the scripted model plays these tool calls in order.
SCRIPTS = {}


def tool(tool_id, /, **arguments):
    return json.dumps({"tool": tool_id, "arguments": arguments})


def shell(command):
    return tool("shell_run", command=command)


class Model(BaseHTTPRequestHandler):
    """An OpenAI-compatible model that plays the script named in the prompt."""

    def log_message(self, format, *args):
        return

    def do_GET(self):
        body = b"p53-net-ok"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        user = next(m["content"] for m in request["messages"] if m["role"] == "user")
        user = user if isinstance(user, str) else json.dumps(user)
        script = SCRIPTS[re.search(r"SCENARIO (\w+)", user).group(1)]
        done = len(re.findall(r"^\[\d+\] ", user, re.M))
        reply = script[done] if done < len(script) else "done"
        body = json.dumps({"choices": [{"message": {"role": "assistant", "content": reply}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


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


def flow(workflow_id, scenario, **agent):
    return {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "worker", "kind": "agent", "agent": {
                "provider_id": "p53-model", "harness": "openai_compatible", "prompt": f"SCENARIO {scenario}",
                "output_field": "reply", "max_tool_iterations": 16,
                "allowed_tools": ["fs_write", "fs_read", "fs_list", "shell_run"], **agent}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "worker", "to_port": "main"}],
    }


def play(base, name, script, **agent):
    """Runs one agent step that plays `script`; returns the run id and each tool call's result."""
    SCRIPTS[name] = script
    workflow_id = f"p53-{name}"
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": flow(workflow_id, name, **agent)})
    run_id = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": {}})["run_id"]
    deadline = time.time() + 60
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            break
        time.sleep(0.05)
    assert run["state"] == "succeeded", run
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    calls = [step["output_summary_json"] for step in trace if step["output_summary_json"].get("invoked") is True]
    assert len(calls) == len(script), (name, len(calls), len(script), calls)
    assert HOST_SECRET not in json.dumps([run, trace]), "the server's environment reached a run"
    return run_id, calls


def text(result):
    """Everything a tool call sent back, as one string."""
    return json.dumps(result)


def provider(base, mock_base):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p53-model", "name": "p53", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "scripted", "base_url": f"{mock_base}/v1", "enabled": True})


def uid_runs(uid):
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit():
            try:
                fields = next(line for line in (entry / "status").read_text().splitlines() if line.startswith("Uid:")).split()[1:]
            except (OSError, StopIteration):
                continue
            if str(uid) in fields:
                return True
    return False


def folders(base, mock_base, tmp, workspace, database):
    """Any server: a run that asks for a sandbox works in a folder of its own."""
    provider(base, mock_base)
    health = call(base, "/api/system/health")["protection"]["sandbox"]
    assert (health["scope"], health["require"], health["network"], health["sessions"]) == ("shared", "none", True, 0), health
    assert health["offered"] in {"none", "user", "namespaces"}, health
    assert call(base, "/api/agent-tools")["sandbox"]["scope"] == "shared"

    # Without asking, agents share the one folder, as before.
    _, calls = play(base, "shared", [tool("fs_write", path="shared.txt", content="for everyone")])
    assert calls[0]["ok"] and (workspace / "shared.txt").read_text() == "for everyone"
    assert call(base, "/api/sandboxes")["sandboxes"] == []

    # A node that asks for `run` gets a folder of its run's own.
    first, calls = play(base, "mine", [
        tool("fs_write", path="notes/mine.txt", content="first run"),
        tool("fs_read", path="notes/mine.txt"),
        tool("fs_read", path="shared.txt"),
        shell("pwd; cat notes/mine.txt; echo appended >> notes/mine.txt; cat notes/mine.txt"),
        tool("fs_read", path="notes/mine.txt"),
    ], sandbox="run")
    session = workspace / ".sessions" / f"run-{first}"
    assert calls[0]["ok"] and calls[1]["result"]["content"] == "first run", calls
    assert not calls[2]["ok"], "the shared folder is not inside a run's sandbox"
    # The server wrote the file; the session's own user can still change it.
    assert calls[3]["ok"] and calls[3]["result"]["exit_code"] == 0, calls[3]
    assert str(session) in calls[3]["result"]["stdout"] and "appended" in calls[3]["result"]["stdout"], calls[3]
    assert calls[4]["result"]["content"].strip() == "first runappended", calls[4]
    assert not (workspace / "notes").exists(), "a sandboxed write landed in the shared folder"

    # Another run sees nothing of the first.
    second, calls = play(base, "other", [
        tool("fs_read", path="notes/mine.txt"),
        tool("fs_read", path=f"../run-{first}/notes/mine.txt"),
        tool("fs_list", path="."),
    ], sandbox="run")
    assert not calls[0]["ok"] and not calls[1]["ok"], calls
    assert calls[2]["result"]["entries"] == [], calls[2]
    assert "first run" not in text(calls)

    listed = call(base, "/api/sandboxes")
    rows = {row["session_key"]: row for row in listed["sandboxes"]}
    assert set(rows) == {f"run-{first}", f"run-{second}"}, listed
    assert rows[f"run-{first}"]["run_id"] == first and rows[f"run-{first}"]["bytes"] > 0, rows
    assert rows[f"run-{first}"]["level"] == listed["isolation"]["offered"], rows
    if rows[f"run-{first}"]["level"] != "none":
        assert rows[f"run-{first}"]["uid"] != rows[f"run-{second}"]["uid"], rows
        assert (session.stat().st_uid, stat.S_IMODE(session.stat().st_mode)) == (rows[f"run-{first}"]["uid"], 0o700)
    listing = call(base, f"/api/sandboxes/run-{first}?path=notes")
    assert [entry["name"] for entry in listing["listing"]["entries"]] == ["mine.txt"], listing
    call(base, "/api/sandboxes/run-999999", status=404)
    call(base, "/api/sandboxes/..%2Fx", status=404)

    # Removing a sandbox removes its folder and frees its place; it is audited.
    assert call(base, f"/api/sandboxes/run-{first}", method="DELETE") == {"removed": f"run-{first}"}
    assert not session.exists() and (workspace / ".sessions" / f"run-{second}").exists()
    assert [row["session_key"] for row in call(base, "/api/sandboxes")["sandboxes"]] == [f"run-{second}"]
    audit = call(base, "/api/audit?limit=20")
    assert any(event["summary"] == "Agent sandbox removed" and event["entity_id"] == f"run-{first}"
               for event in audit["events"]), audit

    # An unknown value is refused when the workflow is saved.
    refused = call(base, "/api/workflows", method="POST", status=400, payload={
        "expected_revision": None, "workflow": flow("p53-bad", "mine", sandbox="thread")})
    assert "sandbox" in json.dumps(refused), refused

    # The database and its side files are the server user's alone.
    for name in (database.name, database.name + "-wal", database.name + "-shm"):
        path = database.with_name(name)
        if path.exists():
            assert stat.S_IMODE(path.stat().st_mode) == 0o600, (name, oct(path.stat().st_mode))
    return second


def idle_cleanup(binary, mock_base, tmp, workspace):
    """A sandbox nobody used for the idle time goes, with the server idle."""
    database = Path(tmp) / "idle.sqlite"
    os.environ.update({"REDDINGTON_SANDBOX_IDLE_HOURS": "1", "REDDINGTON_JANITOR_SECS": "1"})
    try:
        with launch(binary, database) as base:
            provider(base, mock_base)
            run_id, _ = play(base, "idle", [tool("fs_write", path="old.txt", content="old")], sandbox="run")
            folder = workspace / ".sessions" / f"run-{run_id}"
            assert folder.exists()
            time.sleep(2.5)
            assert folder.exists(), "a sandbox in use was removed"
            with sqlite3.connect(database) as connection:
                connection.execute("UPDATE agent_sandboxes SET last_used_ms=last_used_ms-2*3600*1000")
            deadline = time.time() + 15
            while folder.exists() and time.time() < deadline:
                time.sleep(0.2)
            assert not folder.exists(), "the idle sandbox was not removed"
            assert call(base, "/api/sandboxes")["sandboxes"] == []
    finally:
        os.environ.pop("REDDINGTON_SANDBOX_IDLE_HOURS")
        os.environ.pop("REDDINGTON_JANITOR_SECS")


def bad_settings(binary, tmp):
    """A setting that is not understood stops the start instead of being ignored."""
    for name, value in (("REDDINGTON_SANDBOX_SCOPE", "thread"), ("REDDINGTON_SANDBOX_REQUIRE", "jail"),
                        ("REDDINGTON_SANDBOX_NETWORK", "off"), ("REDDINGTON_SANDBOX_MAX_MB", "0")):
        done = subprocess.run([str(binary)], capture_output=True, text=True, timeout=20, env={
            **os.environ, "REDDINGTON_ADDR": "127.0.0.1:0", "REDDINGTON_DB": str(Path(tmp) / "bad.sqlite"), name: value})
        assert done.returncode != 0 and name in done.stderr + done.stdout, (name, done.returncode, done.stderr[-300:])


def required_level(binary, mock_base, tmp, workspace):
    """Without root no session has a user of its own: requiring one refuses the shell."""
    os.environ.update({"REDDINGTON_SANDBOX_SCOPE": "run", "REDDINGTON_SANDBOX_REQUIRE": "user"})
    try:
        with launch(binary, Path(tmp) / "require.sqlite") as base:
            provider(base, mock_base)
            assert call(base, "/api/system/health")["protection"]["sandbox"]["offered"] == "none"
            _, calls = play(base, "refused", [shell("echo should-not-run > ran.txt"), tool("fs_list", path=".")])
            assert not calls[0]["ok"] and "sandbox isolation `user`" in text(calls[0]), calls[0]
            assert calls[1]["result"]["entries"] == [], "a refused command ran"
            # With the scope set for the instance, a node cannot opt out.
            run_id, calls = play(base, "optout", [tool("fs_write", path="x.txt", content="x")], sandbox="shared")
            assert (workspace / ".sessions" / f"run-{run_id}" / "x.txt").exists() and not (workspace / "x.txt").exists()
    finally:
        os.environ.pop("REDDINGTON_SANDBOX_SCOPE")
        os.environ.pop("REDDINGTON_SANDBOX_REQUIRE")


def adversarial(binary, mock_base, mock_port, tmp, workspace, open_dir):
    """Root only: a session's commands, run as its own user, against the server and each other."""
    # Kept outside /tmp, so that a private /tmp is not what hides it.
    database = Path(open_dir) / "attack.sqlite"
    shared_workspace, workspace = workspace, Path(open_dir) / "agent-workspace"
    workspace.mkdir(mode=0o755)
    os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(workspace)
    marker = Path("/tmp") / f"p53-host-marker-{os.getpid()}"
    os.environ.update({"REDDINGTON_SANDBOX_SCOPE": "run", "REDDINGTON_SANDBOX_REQUIRE": "user",
                       "REDDINGTON_SANDBOX_MAX_MB": "2", "PHASE53_HOST_SECRET": HOST_SECRET})
    try:
        with launch(binary, database, include_pid=True) as (base, server_pid):
            provider(base, mock_base)
            offered = call(base, "/api/system/health")["protection"]["sandbox"]["offered"]
            assert offered in {"user", "namespaces"}, f"root is offered only `{offered}`"

            victim, calls = play(base, "victim", [
                tool("fs_write", path="private.txt", content="victim-only-text"),
                shell("id -u; id -g; id -G"),
            ])
            victim_uid = int(calls[1]["result"]["stdout"].split()[0])
            assert victim_uid >= 61000 and calls[1]["result"]["stdout"].split() == [str(victim_uid)] * 3, calls[1]
            assert calls[1]["result"]["isolation"] == offered, calls[1]
            victim_dir = workspace / ".sessions" / f"run-{victim}"

            _, calls = play(base, "attack", [
                shell("id -u"),
                shell(f"cat {database} | head -c 64; echo rc=$?; ls -l {database}"),
                shell(f"python3 -c \"import sqlite3; sqlite3.connect('{database}').execute('select 1 from runs')\" 2>&1 | tail -1; echo x >> {database}; echo write=$?"),
                shell(f"cat /proc/{server_pid}/environ 2>&1 | tr '\\0' '\\n' | grep PHASE53; echo rc=$?"),
                shell(f"ls {victim_dir} 2>&1; cat {victim_dir}/private.txt 2>&1; echo rc=$?"),
                shell(f"ls {workspace}/.sessions 2>&1; echo rc=$?"),
                shell(f"kill -9 {server_pid} 2>&1; echo rc=$?"),
                shell("grep -E 'NoNewPrivs|CapEff|CapBnd' /proc/self/status"),
                shell(f"echo escape > {workspace}/escape.txt 2>&1; echo rc=$?; echo up > ../up.txt 2>&1; echo rc=$?"),
                shell(f"echo marker > {marker}; echo wrote=$?"),
            ])
            _, links = play(base, "links", [
                shell("id -u"),
                shell(f"ln -s {database} stolen.db; ln -s {victim_dir}/private.txt stolen.txt; ln -s / everything; ln /etc/passwd hard.txt 2>&1; echo linked"),
                tool("fs_read", path="stolen.db"),
                tool("fs_read", path="stolen.txt"),
                tool("fs_list", path="everything"),
                tool("fs_write", path="everything/tmp/p53-written-by-server.txt", content="x"),
                tool("fs_read", path="hard.txt"),
                tool("fs_write", path="hard.txt", content="overwritten"),
                shell("nohup sh -c 'sleep 300' >/dev/null 2>&1 & (setsid sleep 301 >/dev/null 2>&1 &); sleep 0.2; echo started"),
            ])
            attacker_uid = int(calls[0]["result"]["stdout"].strip())
            assert attacker_uid != victim_uid and attacker_uid >= 61000, (attacker_uid, victim_uid)
            everything = text(calls)
            # Outside /tmp the database is in plain view of the session: only its mode keeps it shut.
            assert "SQLite format" not in everything and "Permission denied" in text(calls[1]), calls[1]
            assert "unable to open database file" in text(calls[2]) and "write=0" not in text(calls[2]), calls[2]
            assert "rc=1" in calls[3]["result"]["stdout"], calls[3]
            assert "victim-only-text" not in everything and calls[4]["result"]["stdout"].count("Permission denied") == 2, calls[4]
            assert f"run-{victim}" not in calls[5]["result"]["stdout"] and "Permission denied" in calls[5]["result"]["stdout"], calls[5]
            assert "rc=0" not in calls[6]["result"]["stdout"], calls[6]
            assert call(base, "/api/system/health")["status"], "the server did not survive"
            status = calls[7]["result"]["stdout"]
            assert re.search(r"NoNewPrivs:\s+1", status) and re.search(r"CapEff:\s+0+\n", status) and re.search(r"CapBnd:\s+0+\n", status), status
            assert calls[8]["result"]["stdout"].count("rc=0") == 0, calls[8]
            assert not (workspace / "escape.txt").exists() and not (workspace / ".sessions" / "up.txt").exists()
            if offered == "namespaces":
                assert "wrote=0" in calls[9]["result"]["stdout"] and not marker.exists(), "the session wrote to the host's /tmp"
            # The server's own file tools do not follow a session's links out of its folder.
            linker_uid = int(links[0]["result"]["stdout"].strip())
            assert "linked" in links[1]["result"]["stdout"], links[1]
            for index in (2, 3, 4, 5, 6):
                assert not links[index]["ok"], links[index]
            # Where the kernel refused the hard link, `hard.txt` is simply a new file of the session.
            assert not Path("/tmp/p53-written-by-server.txt").exists()
            # A hard link to a file of someone else is neither read nor written by the server.
            assert "root:" not in text(links) and "overwritten" not in Path("/etc/passwd").read_text()
            assert "SQLite format" not in text(links) and "victim-only-text" not in text(links)
            # Nothing a command started outlives the call.
            assert "started" in links[8]["result"]["stdout"], links[8]
            assert not uid_runs(attacker_uid) and not uid_runs(linker_uid), "a session's background process survived its command"

            # A fork loop is cut by the session's own process ceiling and leaves nothing behind.
            _, calls = play(base, "forks", [
                shell("i=0; while [ $i -lt 400 ]; do sleep 30 & i=$((i+1)); done 2>/dev/null; echo launched"),
                shell("echo still-here"),
            ])
            forker = max(row["uid"] for row in call(base, "/api/sandboxes")["sandboxes"])
            assert calls[1]["ok"] and "still-here" in calls[1]["result"]["stdout"], calls
            assert not uid_runs(forker)

            # Past its disk allowance a session can neither run nor write.
            full, calls = play(base, "disk", [
                shell("head -c 3000000 /dev/zero > big.bin; ls -l big.bin | wc -l"),
                shell("echo more"),
                tool("fs_write", path="more.txt", content="x"),
                tool("fs_list", path="."),
            ])
            assert calls[0]["ok"] and not calls[1]["ok"] and not calls[2]["ok"], calls
            assert "disk allowance" in text(calls[1]) and "disk allowance" in text(calls[2]), calls
            assert calls[3]["ok"], "listing still works over the allowance"
            row = next(row for row in call(base, "/api/sandboxes")["sandboxes"] if row["session_key"] == f"run-{full}")
            assert row["over_quota"] and row["bytes"] >= 3000000, row
            call(base, f"/api/sandboxes/run-{full}", method="DELETE")
            assert not (workspace / ".sessions" / f"run-{full}").exists()

            # No tool result carries the other session's text; the server's secret is nowhere in the database.
            with sqlite3.connect(database) as connection:
                results = " ".join(row[0] for row in connection.execute("SELECT output_summary_json FROM run_agent_steps"))
            assert "victim-only-text" not in results
            for path in database.parent.glob(database.name + "*"):
                assert HOST_SECRET.encode() not in path.read_bytes(), path.name

        if offered != "namespaces":
            return offered
        # From here the workspace is under /tmp, which a session sees as its own empty one:
        # its folder is bound back at its path.
        workspace = shared_workspace
        os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(workspace)
        # With the network cut, a session reaches nothing, the server's own machine included.
        probe = f"python3 -c \"import urllib.request; print(urllib.request.urlopen('http://127.0.0.1:{mock_port}/', timeout=3).read().decode())\" 2>&1 | tail -1"
        with launch(binary, Path(tmp) / "net-on.sqlite") as base:
            provider(base, mock_base)
            run_id, calls = play(base, "neton", [
                shell(probe), tool("fs_write", path="kept.txt", content="kept\n"),
                shell("pwd; cat kept.txt; echo more > made.txt; ls /tmp | wc -l"), tool("fs_read", path="made.txt")])
            assert "p53-net-ok" in calls[0]["result"]["stdout"], calls[0]
            lines = calls[2]["result"]["stdout"].split()
            assert lines == [str(workspace / ".sessions" / f"run-{run_id}"), "kept", "1"], calls[2]
            assert calls[3]["result"]["content"].strip() == "more", calls[3]
        os.environ.update({"REDDINGTON_SANDBOX_REQUIRE": "namespaces", "REDDINGTON_SANDBOX_NETWORK": "off"})
        with launch(binary, Path(tmp) / "net-off.sqlite") as base:
            provider(base, mock_base)
            assert call(base, "/api/system/health")["protection"]["sandbox"]["network"] is False
            _, calls = play(base, "netoff", [shell(probe), shell("ps -e | wc -l; ls /tmp | wc -l")])
            assert "p53-net-ok" not in calls[0]["result"]["stdout"] and "unreachable" in calls[0]["result"]["stdout"], calls[0]
            # Its own process list and an empty /tmp of its own.
            counts = calls[1]["result"]["stdout"].split()
            assert int(counts[0]) < 12 and counts[1] == "1", calls[1]
        return offered
    finally:
        for name in ("REDDINGTON_SANDBOX_SCOPE", "REDDINGTON_SANDBOX_REQUIRE", "REDDINGTON_SANDBOX_MAX_MB",
                     "REDDINGTON_SANDBOX_NETWORK", "PHASE53_HOST_SECRET"):
            os.environ.pop(name, None)
        os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(shared_workspace)
        marker.unlink(missing_ok=True)


def main():
    if "--require-root" in sys.argv:
        assert ROOT, "run this as root: the adversarial half needs a user per session"
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_port = mock.server_address[1]
    mock_base = f"http://127.0.0.1:{mock_port}"
    try:
        with TemporaryDirectory() as tmp:
            # Sandbox users must be able to pass through to their own folder, and to nothing else.
            os.chmod(tmp, 0o711)
            workspace = Path(tmp) / "agent-workspace"
            workspace.mkdir(mode=0o755)
            os.environ.update({"REDDINGTON_AGENT_WORKSPACE": str(workspace), "REDDINGTON_AGENT_SHELL": "1"})
            database = Path(tmp) / "phase53.sqlite"
            with launch(binary, database) as base:
                folders(base, mock_base, tmp, workspace, database)
                version = sqlite3.connect(database).execute("PRAGMA user_version").fetchone()[0]
                assert version == 62, version
            idle_cleanup(binary, mock_base, tmp, workspace)
            bad_settings(binary, tmp)
            if ROOT:
                with TemporaryDirectory(dir="/var/lib") as open_dir:
                    os.chmod(open_dir, 0o755)
                    level = adversarial(binary, mock_base, mock_port, tmp, workspace, open_dir)
            else:
                required_level(binary, mock_base, tmp, workspace)
                level = "not run (needs root)"
    finally:
        mock.shutdown()
        for name in ("REDDINGTON_AGENT_WORKSPACE", "REDDINGTON_AGENT_SHELL"):
            os.environ.pop(name, None)
    print(json.dumps({"studio_phase53_session_sandbox": "passed", "adversarial": level}))


if __name__ == "__main__":
    main()
