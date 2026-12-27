"""Compute hosts over SSH, against a real `sshd` on this machine: a pinned host
key, sessions only a person opens, commands, jobs, transfers, and the stop of
what a session left running."""

import getpass
import json
import os
import re
import socket
import sqlite3
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

HOST_SECRET = "phase54-server-env-value-that-must-not-travel"
SCRIPTS = {}


def tool(tool_id, /, **arguments):
    return json.dumps({"tool": tool_id, "arguments": arguments})


class Model(BaseHTTPRequestHandler):
    """An OpenAI-compatible model that plays the script named in the prompt.
    `{job}` in a step becomes the job id an earlier step returned."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        user = next(m["content"] for m in request["messages"] if m["role"] == "user")
        user = user if isinstance(user, str) else json.dumps(user)
        script = SCRIPTS[re.search(r"SCENARIO (\w+)", user).group(1)]
        done = len(re.findall(r"^\[\d+\] ", user, re.M))
        reply = script[done] if done < len(script) else "done"
        jobs = re.findall(r'"job":\s*\\?"(j\d+)', user)
        if jobs:
            reply = reply.replace("{job}", jobs[-1])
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
        response = urlopen(Request(base + path, body, headers, method=method), timeout=60)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (method, path, response.status, status, raw[:600])
        try:
            return json.loads(raw) if raw else None
        except json.JSONDecodeError:
            return raw.decode(errors="replace")


TOOLS = ["fs_write", "fs_read", "compute_hosts", "compute_request", "compute_run", "compute_logs",
         "compute_push", "compute_pull"]


def play(base, name, script, mode="full_access", ran=True):
    """Runs one agent step that plays `script`; returns each tool call's result."""
    SCRIPTS[name] = script
    workflow_id = f"p54-{name}"
    call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "worker", "kind": "agent", "agent": {
                "provider_id": "p54-model", "harness": "openai_compatible", "prompt": f"SCENARIO {name}",
                "output_field": "reply", "max_tool_iterations": 16, "allowed_tools": TOOLS}}],
        "edges": [{"from": "start", "from_port": "main", "to": "worker", "to_port": "main"}]}})
    run_id = call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": {}})["run_id"]
    deadline = time.time() + 90
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            break
        time.sleep(0.05)
    assert run["state"] == "succeeded", run
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    # Every scripted call is on the record; `ran` is whether it got as far as running.
    calls = [step["output_summary_json"] for step in trace if "ok" in step["output_summary_json"]]
    assert len(calls) == len(script), (name, len(calls), len(script), calls)
    assert all(item["invoked"] is ran for item in calls), (name, ran, calls)
    assert HOST_SECRET not in json.dumps([run, trace]), "the server's environment reached a run"
    return calls


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def keygen(path):
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)], check=True)
    return " ".join(Path(f"{path}.pub").read_text().split()[:2])


def start_sshd(folder, port, client_public):
    """A real SSH server for this user only, with keys made for this test."""
    privsep = Path("/run/sshd")
    if not privsep.exists():
        assert os.geteuid() == 0, "sshd needs /run/sshd: create it with `sudo mkdir -p /run/sshd`"
        privsep.mkdir(parents=True)
    host_key = keygen(folder / "host_key")
    (folder / "authorized_keys").write_text(client_public + "\n")
    (folder / "authorized_keys").chmod(0o600)
    (folder / "sshd_config").write_text(
        f"Port {port}\nListenAddress 127.0.0.1\nHostKey {folder}/host_key\n"
        f"AuthorizedKeysFile {folder}/authorized_keys\nPasswordAuthentication no\n"
        f"KbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\nPermitRootLogin yes\n"
        f"PidFile {folder}/sshd.pid\nMaxStartups 50\n")
    sshd = subprocess.Popen(["/usr/sbin/sshd", "-D", "-f", str(folder / "sshd_config"), "-E", str(folder / "sshd.log")])
    deadline = time.time() + 10
    while time.time() < deadline:
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", port)) == 0:
                return sshd, host_key
        assert sshd.poll() is None, (folder / "sshd.log").read_text()[-500:]
        time.sleep(0.1)
    raise AssertionError("sshd did not start: " + (folder / "sshd.log").read_text()[-500:])


def running(marker):
    """Whether a process whose command line holds `marker` is alive on this machine."""
    for entry in Path("/proc").iterdir():
        if entry.name.isdigit() and int(entry.name) != os.getpid():
            try:
                if marker in (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace"):
                    return True
            except OSError:
                continue
    return False


def wait_until(condition, seconds, message):
    deadline = time.time() + seconds
    while time.time() < deadline:
        if condition():
            return
        time.sleep(0.2)
    raise AssertionError(message)


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    sshd = None
    try:
        with TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            keys = tmp / "keys"
            keys.mkdir(mode=0o700)
            client_public = keygen(keys / "client_key")
            private_key = (keys / "client_key").read_text()
            impostor_key = keygen(keys / "impostor_key")
            port = free_port()
            sshd, host_key = start_sshd(keys, port, client_public)
            workspace = tmp / "agent-workspace"
            workspace.mkdir()
            remote = tmp / "remote_work"
            database = tmp / "phase54.sqlite"
            os.environ.update({
                "REDDINGTON_AGENT_WORKSPACE": str(workspace), "P54_KEY_FILE": str(keys / "client_key"),
                "P54_LOOSE_KEY": str(keys / "loose_key"),
                "PHASE54_HOST_SECRET": HOST_SECRET, "REDDINGTON_JANITOR_SECS": "1"})
            draft = {"id": "gpu-box", "name": "GPU box", "host": "127.0.0.1", "port": port,
                     "username": getpass.getuser(), "identity_file_env": "P54_KEY_FILE",
                     "workdir": str(remote), "max_minutes": 30, "idle_minutes": 5}
            with launch(binary, database) as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "p54-model", "name": "p54", "kind": "openai_compatible", "classification": "standard",
                    "locality": "local", "model_id": "scripted", "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1",
                    "enabled": True})

                # A host is plain names. A key or a path where the variable's NAME goes is refused.
                for field, value in (("identity_file_env", str(keys / "client_key")),
                                     ("identity_file_env", private_key.splitlines()[0]),
                                     ("host", "-oProxyCommand=touch${IFS}/tmp/p54-owned"),
                                     ("username", "root;id"), ("workdir", "/srv/$(id)"),
                                     ("host_key", "ssh-ed25519 AAAA extra words")):
                    refused = call(base, "/api/compute/hosts", method="POST", status=400, payload={**draft, field: value})
                    assert private_key.splitlines()[1] not in json.dumps(refused)
                call(base, "/api/compute/hosts", method="POST", status=422, payload={**draft, "private_key": "x"})

                # Without a pinned key a host can be saved and scanned, and nothing else.
                saved = call(base, "/api/compute/hosts", method="POST", payload=draft)
                assert saved["identity_status"] == "SET" and "host_key" not in saved, saved
                call(base, "/api/compute/hosts/gpu-box/test", method="POST", payload={}, status=400)
                refused = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box"}, status=400)
                assert "pin the host's public key" in json.dumps(refused), refused
                scanned = call(base, "/api/compute/hosts/gpu-box/scan", method="POST", payload={})
                printed = subprocess.run(["ssh-keygen", "-lf", str(keys / "host_key.pub")], capture_output=True, text=True).stdout.split()[1]
                offered = {key["host_key"]: key["fingerprint"] for key in scanned["keys"]}
                assert offered.get(host_key) == printed and scanned["pinned"] is None, (scanned, printed)

                # Pinned to another machine's key, the host is not trusted: no test, no session.
                call(base, "/api/compute/hosts", method="POST", payload={**draft, "host_key": impostor_key})
                refused = call(base, "/api/compute/hosts/gpu-box/test", method="POST", payload={}, status=400)
                assert "not the pinned one" in json.dumps(refused), refused
                call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box"}, status=400)
                assert call(base, "/api/compute")["sessions"] == []

                # A missing key file is said by name, never by path.
                os.environ["P54_ABSENT"] = str(keys / "no-such-key")
                absent = call(base, "/api/compute/hosts", method="POST", payload={**draft, "id": "absent", "identity_file_env": "P54_UNSET_NAME", "host_key": host_key})
                assert absent["identity_status"] == "MISSING ENV", absent

                # A key file others can read is refused by ssh; the answer says so without the path.
                (keys / "loose_key").write_text(private_key)
                (keys / "loose_key").chmod(0o644)
                call(base, "/api/compute/hosts", method="POST", payload={**draft, "id": "loose", "identity_file_env": "P54_LOOSE_KEY", "host_key": host_key})
                refused = call(base, "/api/compute/hosts/loose/test", method="POST", payload={}, status=400)
                assert "chmod 600" in json.dumps(refused) and str(keys) not in json.dumps(refused), refused
                call(base, "/api/compute/hosts/loose", method="DELETE")

                pinned = call(base, "/api/compute/hosts", method="POST", payload={**draft, "host_key": host_key})
                assert pinned["host_key_fingerprint"] == printed, pinned
                tested = call(base, "/api/compute/hosts/gpu-box/test", method="POST", payload={})
                assert tested["ok"] and tested["info"]["processors"] >= 1 and tested["info"]["system"].startswith("Linux"), tested

                # No session, no command. An agent can ask; it cannot grant.
                calls = play(base, "nosession", [
                    tool("compute_run", host="gpu-box", command="echo should-not-run > leaked.txt"),
                    tool("compute_push", host="gpu-box", local="x.txt"),
                    tool("compute_request", host="gpu-box", reason="train the small model", minutes=600),
                    tool("compute_run", host="gpu-box", command="echo still-not"),
                    tool("compute_hosts"),
                ])
                assert not calls[0]["ok"] and "no active compute session" in json.dumps(calls[0]), calls[0]
                assert not calls[1]["ok"] and not calls[3]["ok"], calls
                assert calls[2]["result"]["status"] == "requested", calls[2]
                listed = {host["id"]: host for host in calls[4]["result"]["hosts"]}
                assert listed["gpu-box"]["session"]["status"] == "requested", listed
                assert not remote.exists(), "a command ran without a session"
                waiting = call(base, "/api/compute")["sessions"][0]
                assert waiting["status"] == "requested" and waiting["requested_by"].startswith("agent:"), waiting
                # The request is held to the host's own ceiling.
                assert waiting["minutes"] == 30 and waiting["reason"] == "train the small model", waiting

                # A person grants it. One session per host.
                session = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box", "minutes": 10})
                assert session["id"] == waiting["id"] and session["status"] == "active" and session["minutes"] == 10, session
                assert session["granted_by"] == "local-operator" and session["info"]["processors"] >= 1, session
                call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box"}, status=409)
                call(base, "/api/compute/hosts", method="POST", payload={**draft, "host_key": host_key, "host": "127.0.0.2"}, status=409)
                call(base, "/api/compute/hosts/gpu-box", method="DELETE", status=409)
                folder = remote / f"s-{session['id']}"
                # A session is reached only inside its own workspace.
                for action, payload in (("stop", {}), ("run", {"command": "echo other"}), ("deny", {})):
                    call(base, f"/api/compute/sessions/{session['id']}/{action}?workspace_id=elsewhere", method="POST", payload=payload, status=404)
                assert call(base, "/api/compute?workspace_id=elsewhere") == {"hosts": [], "sessions": []}

                # Outside full_access the command is refused before the host is reached.
                calls = play(base, "careful", [tool("compute_run", host="gpu-box", command="echo no > careful.txt")],
                             mode="auto", ran=False)
                assert not calls[0]["ok"] and "full_access" in json.dumps(calls[0]), calls[0]
                assert not (folder / "careful.txt").exists()

                calls = play(base, "work", [
                    tool("compute_run", host="gpu-box", command="echo hello-$((40+2)); pwd; echo \"k=${PHASE54_HOST_SECRET:-unset}\""),
                    tool("compute_run", host="gpu-box", command="printf '%s|' \"it's\" 'a \"b\"' \"$(echo sub)\"; echo; false"),
                    tool("fs_write", path="data/in.txt", content="payload from the workspace"),
                    tool("compute_push", host="gpu-box", local="data/in.txt", remote="inputs/in.txt"),
                    tool("compute_run", host="gpu-box", command="tr a-z A-Z < inputs/in.txt > out.txt; cat out.txt"),
                    tool("compute_pull", host="gpu-box", remote="out.txt", local="results/out.txt"),
                    tool("fs_read", path="results/out.txt"),
                    tool("compute_push", host="gpu-box", local="data/in.txt", remote="../escaped.txt"),
                    tool("compute_pull", host="gpu-box", remote="/etc/passwd", local="passwd.txt"),
                    tool("compute_push", host="gpu-box", local="../outside.txt", remote="x.txt"),
                    tool("compute_run", host="gpu-box", command="sleep 20; echo late", timeout_s=1),
                    tool("compute_run", host="gpu-box", command="echo tick-54; sleep 31337", detach=True),
                    tool("compute_logs", host="gpu-box", job="{job}"),
                    tool("compute_logs", host="gpu-box", job="j1;id"),
                    tool("compute_run", host="absent", command="echo no"),
                ])
                first = calls[0]["result"]
                assert first["exit_code"] == 0 and first["stdout"].split("\n") == ["hello-42", str(folder), "k=unset"], first
                # The command reaches the host's shell as written: quotes and substitutions are its own.
                assert calls[1]["result"]["stdout"] == "it's|a \"b\"|sub|" and calls[1]["result"]["exit_code"] == 1, calls[1]
                assert calls[3]["result"] == {"remote": "inputs/in.txt", "bytes": 26}, calls[3]
                assert (folder / "inputs" / "in.txt").read_text() == "payload from the workspace"
                assert folder.stat().st_mode & 0o077 == 0, oct(folder.stat().st_mode)
                assert calls[4]["result"]["stdout"] == "PAYLOAD FROM THE WORKSPACE", calls[4]
                assert calls[5]["result"] == {"local": "results/out.txt", "bytes": 26}, calls[5]
                assert calls[6]["result"]["content"] == "PAYLOAD FROM THE WORKSPACE", calls[6]
                assert (workspace / "results" / "out.txt").exists()
                for index in (7, 8, 9, 13, 14):
                    assert not calls[index]["ok"], calls[index]
                assert not (remote / "escaped.txt").exists() and not (workspace / "passwd.txt").exists()
                assert calls[10]["result"]["timed_out"] is True and "late" not in calls[10]["result"]["stdout"], calls[10]
                assert calls[11]["result"]["state"] == "running" and re.fullmatch(r"j\d+", calls[11]["result"]["job"]), calls[11]
                assert calls[12]["result"]["state"] == "running" and calls[12]["result"]["log"] == "tick-54", calls[12]
                assert running("sleep 31337"), "the detached job is not running"

                # A person can run a command in the session too, and stopping it stops its jobs on the host.
                ran = call(base, f"/api/compute/sessions/{session['id']}/run", method="POST", payload={"command": "ls; echo done"})
                assert "out.txt" in ran["stdout"] and ran["exit_code"] == 0, ran
                stopped = call(base, f"/api/compute/sessions/{session['id']}/stop", method="POST", payload={})
                assert stopped["session"]["status"] == "ended" and stopped["session"]["end_reason"] == "stopped", stopped
                assert stopped["jobs_stopped"] == 1 and stopped["cleanup"] == "done", stopped
                wait_until(lambda: not running("sleep 31337"), 5, "the job survived the end of its session")
                call(base, f"/api/compute/sessions/{session['id']}/stop", method="POST", payload={}, status=409)
                call(base, f"/api/compute/sessions/{session['id']}/run", method="POST", payload={"command": "echo no"}, status=400)
                calls = play(base, "after", [tool("compute_run", host="gpu-box", command="echo after > after.txt")])
                assert not calls[0]["ok"] and not (folder / "after.txt").exists(), calls[0]

                # A command that has not returned yet is stopped with its session too.
                waiting_run = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box"})
                held = {}
                runner = threading.Thread(target=lambda: held.update(call(
                    base, f"/api/compute/sessions/{waiting_run['id']}/run", method="POST",
                    payload={"command": "sleep 31339; echo survived", "timeout_s": 120})))
                runner.start()
                wait_until(lambda: running("sleep 31339"), 10, "the foreground command did not start")
                stopped = call(base, f"/api/compute/sessions/{waiting_run['id']}/stop", method="POST", payload={})
                assert stopped["jobs_stopped"] == 1, stopped
                runner.join(15)
                assert not runner.is_alive() and not running("sleep 31339"), "the command outlived its session"
                assert held["exit_code"] != 0 and "survived" not in held["stdout"], held
                assert not list((remote / f"s-{waiting_run['id']}" / ".rdt").glob("f*")), "run files were left behind"

                # A session nobody uses ends by itself, with the server idle, and its job is stopped.
                second = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box"})
                assert second["id"] != session["id"] and second["minutes"] == 30, second
                calls = play(base, "idle", [tool("compute_run", host="gpu-box", command="sleep 31338", detach=True)])
                assert calls[0]["ok"] and running("sleep 31338"), calls[0]
                time.sleep(2.5)
                assert call(base, "/api/compute")["sessions"][0]["status"] == "active", "a session in use was ended"
                with sqlite3.connect(database) as connection:
                    connection.execute("UPDATE compute_sessions SET last_used_ms=last_used_ms-6*60*1000 WHERE id=?", (second["id"],))
                wait_until(lambda: call(base, "/api/compute")["sessions"][0]["status"] == "ended", 15, "the idle session did not end")
                assert call(base, "/api/compute")["sessions"][0]["end_reason"] == "idle"
                wait_until(lambda: not running("sleep 31338"), 5, "the job survived its idle session")

                # A request can be denied, and its time alone ends a session.
                play(base, "ask", [tool("compute_request", host="gpu-box", reason="again")])
                asked = call(base, "/api/compute")["sessions"][0]
                denied = call(base, f"/api/compute/sessions/{asked['id']}/deny", method="POST", payload={})
                assert denied["status"] == "denied", denied
                third = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box", "minutes": 1})
                with sqlite3.connect(database) as connection:
                    connection.execute("UPDATE compute_sessions SET expires_ms=expires_ms-2*60*1000 WHERE id=?", (third["id"],))
                calls = play(base, "late", [tool("compute_run", host="gpu-box", command="echo too-late")])
                assert not calls[0]["ok"], calls[0]
                wait_until(lambda: call(base, "/api/compute")["sessions"][0].get("end_reason") == "time", 15, "the session did not end at its time")

                wait_until(lambda: call(base, "/api/compute")["sessions"][0].get("cleaned_ms"), 15, "the host's confirmation was not recorded")

                # The server goes down with a session open and its job running.
                orphan = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box", "minutes": 1})
                calls = play(base, "orphan", [tool("compute_run", host="gpu-box", command="sleep 31340", detach=True)])
                assert calls[0]["ok"] and running("sleep 31340"), calls[0]
            with sqlite3.connect(database) as connection:
                connection.execute("UPDATE compute_sessions SET expires_ms=expires_ms-2*60*1000 WHERE id=?", (orphan["id"],))
                # And one more that had ended just before, without the host's confirmation.
                connection.execute("UPDATE compute_sessions SET cleaned_ms=NULL, ended_ms=? WHERE id=?", (int(time.time() * 1000), third["id"]))
            assert running("sleep 31340"), "nothing should have stopped the job while the server was down"
            with launch(binary, database) as base:
                # The next server ends what ran out while it was away, and stops its job on the host.
                wait_until(lambda: not running("sleep 31340"), 20, "the job outlived a restart of the server")
                recovered = {item["id"]: item for item in call(base, "/api/compute")["sessions"]}
                assert recovered[orphan["id"]]["status"] == "ended" and recovered[orphan["id"]]["end_reason"] == "time", recovered[orphan["id"]]
                wait_until(lambda: all(item.get("cleaned_ms") for item in call(base, "/api/compute")["sessions"] if item["status"] == "ended"), 15, "an owed cleanup was not retried")

                audit = call(base, "/api/audit?limit=50")["events"]
                summaries = [event["summary"] for event in audit]
                for expected in ("Compute session opened for 10 min", "Compute session ended (stopped)",
                                 "Compute session ended (idle)", "Compute session request denied"):
                    assert expected in summaries, (expected, summaries)
                call(base, "/api/compute/hosts/gpu-box", method="DELETE")
                call(base, "/api/compute/hosts/gpu-box", method="DELETE", status=404)

                # Only the variable's name is stored or shown: not the key, not its path.
                shown = json.dumps([call(base, "/api/compute"), audit])
                assert "P54_KEY_FILE" not in shown.replace('"identity_file_env": "P54_KEY_FILE"', "")
                version = sqlite3.connect(database).execute("PRAGMA user_version").fetchone()[0]
                assert version == 71, version
            for path in tmp.glob("phase54.sqlite*"):
                stored = path.read_bytes()
                assert private_key.splitlines()[1].encode() not in stored and str(keys).encode() not in stored, path.name
                assert HOST_SECRET.encode() not in stored
            assert str(keys / "client_key") not in shown and private_key.splitlines()[1] not in shown
            assert not Path("/tmp/p54-owned").exists()
    finally:
        mock.shutdown()
        if sshd:
            sshd.terminate()
        for name in ("REDDINGTON_AGENT_WORKSPACE", "P54_KEY_FILE", "PHASE54_HOST_SECRET", "REDDINGTON_JANITOR_SECS", "P54_ABSENT", "P54_LOOSE_KEY"):
            os.environ.pop(name, None)
    print(json.dumps({"studio_phase54_ssh_compute": "passed"}))


if __name__ == "__main__":
    main()
