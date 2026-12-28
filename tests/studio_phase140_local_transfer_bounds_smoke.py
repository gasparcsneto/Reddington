"""Transfer file bounds and hard-link refusal over a local pinned SSH session."""
import getpass
import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase54_ssh_compute_smoke import Model, SCRIPTS, TOOLS, call, free_port, keygen, play, start_sshd, tool

LIMIT = 64 * 1024 * 1024
BINARY = bytes([0, 1, 255, 10, 42])


def script():
    return [
        tool("compute_push", host="gpu-box", local="oversized.bin", remote="oversized.bin"),
        tool("compute_push", host="gpu-box", local="alias.bin", remote="alias.bin"),
        tool("compute_pull", host="gpu-box", remote="fixture.bin", local="alias.bin"),
        tool("compute_push", host="gpu-box", local="normal.bin", remote="uploaded.bin"),
        tool("compute_pull", host="gpu-box", remote="uploaded.bin", local="downloaded.bin"),
    ]


def verify(workspace, remote, calls):
    assert [item["ok"] for item in calls] == [False, False, False, True, True], calls
    assert (workspace / "original.bin").read_bytes() == b"keep"
    assert not (remote / "oversized.bin").exists() and not (remote / "alias.bin").exists()
    assert (remote / "uploaded.bin").read_bytes() == BINARY
    assert (workspace / "downloaded.bin").read_bytes() == BINARY


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    sshd = None
    previous = {key: os.environ.get(key) for key in ("REDDINGTON_AGENT_WORKSPACE", "P140_KEY_FILE")}
    try:
        with TemporaryDirectory() as folder:
            tmp = Path(folder)
            keys = tmp / "keys"
            keys.mkdir(mode=0o700)
            client = keygen(keys / "client_key")
            port = free_port()
            sshd, host_key = start_sshd(keys, port, client)
            workspace = tmp / "workspace"
            workspace.mkdir()
            (workspace / "normal.bin").write_bytes(BINARY)
            (workspace / "original.bin").write_bytes(b"keep")
            os.link(workspace / "original.bin", workspace / "alias.bin")
            with (workspace / "oversized.bin").open("wb") as file:
                file.truncate(LIMIT + 1)
            os.environ.update({"REDDINGTON_AGENT_WORKSPACE": str(workspace),
                               "P140_KEY_FILE": str(keys / "client_key")})
            remote = tmp / "remote"
            with launch(test_binary(), tmp / "phase140.sqlite") as base:
                call(base, "/api/model-providers", method="POST", status=201, payload={
                    "id": "p54-model", "name": "p140", "kind": "openai_compatible",
                    "classification": "standard", "locality": "local", "model_id": "scripted",
                    "base_url": f"http://127.0.0.1:{mock.server_address[1]}/v1", "enabled": True,
                })
                call(base, "/api/compute/hosts", method="POST", payload={
                    "id": "gpu-box", "name": "Local SSH fixture", "host": "127.0.0.1", "port": port,
                    "username": getpass.getuser(), "identity_file_env": "P140_KEY_FILE",
                    "workdir": str(remote), "max_minutes": 30, "idle_minutes": 5, "host_key": host_key,
                })
                session = call(base, "/api/compute/sessions", method="POST", payload={"host_id": "gpu-box", "minutes": 10})
                assert session["status"] == "active", session
                remote_session = remote / f"s-{session['id']}"
                try:
                    # Sessions create their remote directory lazily on first use.
                    # This fixture is pre-existing remote data, not a transfer.
                    remote_session.mkdir(mode=0o700, parents=True, exist_ok=True)
                    (remote_session / "fixture.bin").write_bytes(BINARY)
                    verify(workspace, remote_session, play(base, "transfer140", script()))
                    SCRIPTS["chat140"] = script()
                    call(base, "/api/workflows", method="POST", status=201, payload={
                        "expected_revision": None, "workflow": {
                            "schema_version": 26, "id": "p140-chat", "name": "Transfer chat",
                            "permission_mode": "full_access", "nodes": [
                                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                                {"id": "worker", "kind": "agent", "agent": {
                                    "provider_id": "p54-model", "harness": "openai_compatible",
                                    "prompt": "SCENARIO chat140", "output_field": "reply",
                                    "max_tool_iterations": 16, "allowed_tools": TOOLS,
                                }},
                            ], "edges": [{"from": "start", "from_port": "main",
                                          "to": "worker", "to_port": "main"}],
                        },
                    })
                    thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                        "mode": "workflow", "workflow_id": "p140-chat", "title": "Transfer bounds",
                    })
                    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                                payload={"content": "Check binary transfers"})
                    run_id = turn["assistant"]["run_id"]
                    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
                    verify(workspace, remote_session, [row["output_summary_json"] for row in trace
                           if row["output_summary_json"].get("invoked") is True])
                finally:
                    call(base, f"/api/compute/sessions/{session['id']}/stop", method="POST", payload={})
    finally:
        if sshd is not None:
            sshd.terminate()
            sshd.wait(timeout=10)
        mock.shutdown()
        mock.server_close()
        for key, value in previous.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value
    print(json.dumps({"studio_phase140_local_transfer_bounds": "passed"}))


if __name__ == "__main__":
    main()
