"""Review fixes, part 12: a deleted starter prompt stays deleted, preflight
warns of a provider nothing answers at, model import under a container host
name, a host that floods the connection, and a command longer than the idle
allowance. The compute checks run against a real `sshd` on this machine."""

import getpass
import os
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase54_ssh_compute_smoke import free_port, keygen, start_sshd
from studio_phase60_stop_and_respond_smoke import call, chain


def prompts(base, workspace="default"):
    return {item["id"]: item for item in call(base, f"/api/prompts?workspace_id={workspace}")}


def flooding_sshd(folder, port, client_public):
    """An SSH server that answers every command with output that never ends."""
    folder.mkdir(mode=0o700)
    host_key = keygen(folder / "host_key")
    (folder / "authorized_keys").write_text(client_public + "\n")
    (folder / "authorized_keys").chmod(0o600)
    (folder / "sshd_config").write_text(
        f"Port {port}\nListenAddress 127.0.0.1\nHostKey {folder}/host_key\n"
        f"AuthorizedKeysFile {folder}/authorized_keys\nPasswordAuthentication no\n"
        f"KbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\nPermitRootLogin yes\n"
        f"PidFile {folder}/sshd.pid\nForceCommand yes flood-of-output\n")
    sshd = subprocess.Popen(["/usr/sbin/sshd", "-D", "-f", str(folder / "sshd_config"), "-E", str(folder / "sshd.log")])
    deadline = time.time() + 10
    while time.time() < deadline:
        probe = subprocess.run(["ssh-keyscan", "-p", str(port), "127.0.0.1"], capture_output=True, timeout=5)
        if probe.stdout:
            return sshd, host_key
        assert sshd.poll() is None, (folder / "sshd.log").read_text()[-500:]
        time.sleep(0.2)
    raise AssertionError("the flooding sshd did not start")


def check_prompts(binary, database):
    with launch(binary, database) as base:
        starters = prompts(base)
        assert len(starters) >= 2, starters
        gone, kept = sorted(starters)[:2]
        removed = urlopen(Request(f"{base}/api/prompts/{gone}?workspace_id=default", method="DELETE"), timeout=30)
        assert removed.status in (200, 204), removed.status
        # Reading the list again used to put the starter back.
        for _ in range(3):
            listed = prompts(base)
            assert gone not in listed and kept in listed, sorted(listed)
        assert len(listed) == len(starters) - 1
        call(base, f"/api/prompts/{gone}?workspace_id=default", status=404)
        # A workspace that has never held a prompt still gets its starters.
        call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p74-lab", "name": "P74 lab"})
        assert len(prompts(base, "p74-lab")) == len(starters)
    # Nor does a start of the server bring it back.
    with launch(binary, database) as base:
        listed = prompts(base)
        assert gone not in listed and len(listed) == len(starters) - 1, sorted(listed)


def check_preflight(base):
    def provider(identity, **fields):
        return call(base, "/api/model-providers", method="POST", status=201, payload={
            "id": identity, "name": identity, "classification": "standard", "locality": "local",
            "model_id": "any", "enabled": True, **fields})

    provider("p74-nowhere", kind="llama_local")
    provider("p74-somewhere", kind="openai_compatible", base_url="http://127.0.0.1:9/v1")

    def report(provider_id):
        graph = chain("p74-preflight", [{"id": "ask", "kind": "llm", "model": {"provider_id": provider_id, "prompt": "Hi"}}])
        return call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": graph})

    nowhere = report("p74-nowhere")
    warned = [check for check in nowhere["checks"] if check["code"] == "provider_not_callable"]
    assert len(warned) == 1 and warned[0]["severity"] == "warn" and warned[0]["node_id"] == "ask", nowhere
    assert "base URL" in warned[0]["remediation"], warned
    # A warning, not a refusal: the workflow can still be run.
    assert nowhere["ok"] is True and nowhere["summary"]["warn"] >= 1, nowhere
    somewhere = report("p74-somewhere")
    assert not [check for check in somewhere["checks"] if check["code"] == "provider_not_callable"], somewhere


def check_import(base):
    done = call(base, "/api/providers/discover/import", method="POST", status=201, payload={"models": [
        {"model_id": "qwen2.5-coder", "runtime": "llama.cpp", "base_url": "http://host.docker.internal:8080"},
        {"model_id": "llama3.2", "runtime": "ollama", "base_url": "http://host.docker.internal:11434"},
        {"model_id": "phi4", "runtime": "llama.cpp", "base_url": "http://127.0.0.1:8080"},
    ]})
    kinds = {item["model_id"]: (item["kind"], item["locality"], item["base_url"]) for item in done["imported"]}
    # The first of these used to be refused, and the other two were dropped with it.
    assert kinds == {
        "qwen2.5-coder": ("openai_compatible", "local", "http://host.docker.internal:8080/v1"),
        "llama3.2": ("openai_compatible", "local", "http://host.docker.internal:11434/v1"),
        "phi4": ("llama_local", "local", "http://127.0.0.1:8080"),
    }, done
    assert done["skipped"] == [], done
    again = call(base, "/api/providers/discover/import", method="POST", status=200, payload={"models": [
        {"model_id": "llama3.2", "runtime": "ollama", "base_url": "http://host.docker.internal:11434"}]})
    assert again["imported"] == [] and again["skipped"][0]["reason"] == "already registered", again


@contextmanager
def compute_hosts(tmp):
    keys = tmp / "keys"
    keys.mkdir(mode=0o700)
    client_public = keygen(keys / "client_key")
    os.environ["P74_KEY_FILE"] = str(keys / "client_key")
    servers = []
    try:
        port = free_port()
        sshd, host_key = start_sshd(keys, port, client_public)
        servers.append(sshd)
        flood_port = free_port()
        flood, flood_key = flooding_sshd(tmp / "flood", flood_port, client_public)
        servers.append(flood)
        draft = {"name": "box", "host": "127.0.0.1", "username": getpass.getuser(),
                 "identity_file_env": "P74_KEY_FILE", "workdir": str(tmp / "remote_work"),
                 "max_minutes": 30, "idle_minutes": 1}
        yield draft, port, host_key, flood_port, flood_key
    finally:
        for server in servers:
            server.terminate()
            server.wait(timeout=10)


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        check_prompts(binary, tmp / "prompts.sqlite")

        os.environ["REDDINGTON_JANITOR_SECS"] = "1"
        os.environ.pop("REDDINGTON_LLAMA_PORT", None)
        with compute_hosts(tmp) as (draft, port, host_key, flood_port, flood_key):
            # The key file's name is read when the server starts a call, so it is set before launch.
            with launch(binary, tmp / "phase74.sqlite") as base:
                check_preflight(base)
                check_import(base)

                # A host that never stops writing is cut off at what the call accepts.
                call(base, "/api/compute/hosts", method="POST",
                     payload={**draft, "id": "flood", "port": flood_port, "host_key": flood_key})
                started = time.time()
                refused = call(base, "/api/compute/hosts/flood/test", method="POST", payload={}, status=400, timeout=60)
                took = time.time() - started
                assert "more than this call accepts" in refused["message"], refused
                # It used to read everything sent until the call's 30 seconds ran out.
                assert took < 15, took

                # A command longer than the host's idle allowance (one minute) runs to its end.
                call(base, "/api/compute/hosts", method="POST",
                     payload={**draft, "id": "box", "port": port, "host_key": host_key})
                session = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "box", "minutes": 10})
                assert session["status"] == "active", session
                started = time.time()
                ran = call(base, f"/api/compute/sessions/{session['id']}/run", method="POST", timeout=150,
                           payload={"command": "sleep 68; echo finished", "timeout_s": 120})
                assert time.time() - started >= 68
                assert ran["exit_code"] == 0 and ran["stdout"] == "finished" and not ran["timed_out"], ran
                live = [item for item in call(base, "/api/compute")["sessions"] if item["id"] == session["id"]]
                assert live and live[0]["status"] == "active", live
                call(base, f"/api/compute/sessions/{session['id']}/stop", method="POST", payload={})
    print("phase 74 prompts and preflight smoke passed")


if __name__ == "__main__":
    main()
