"""A completed shared shell tool must not leave detached pipe readers."""
import os
import signal
import sys
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, play, provider, shell


def links(pid):
    result = set()
    for entry in Path(f"/proc/{pid}/fd").iterdir():
        try:
            result.add(os.readlink(entry))
        except FileNotFoundError:
            pass
    return result


def background(marker):
    return shell(f'sleep 60 & printf "%s" "$!" > {marker}; printf retained')


def pid_from(workspace, name):
    pid = int((workspace / name).read_text())
    # Only inspect/kill the fixture started by this test.
    assert Path(f"/proc/{pid}/comm").read_text().strip() == "sleep"
    assert Path(f"/proc/{pid}/cwd").resolve() == workspace
    assert Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")[:2] == [b"sleep", b"60"]
    return pid


def verify_closed(server, workspace, marker):
    peer = pid_from(workspace, marker)
    pipes = {os.readlink(f"/proc/{peer}/fd/{fd}") for fd in (1, 2)}
    assert len(pipes) == 2 and all(link.startswith("pipe:[") for link in pipes), pipes
    assert not (pipes & links(server)), "server still holds the abandoned shell readers"


def cleanup(workspace, marker):
    marker_path = workspace / marker
    if marker_path.exists():
        try:
            os.kill(pid_from(workspace, marker), signal.SIGKILL)
        except FileNotFoundError:
            pass
        finally:
            marker_path.unlink(missing_ok=True)


def main():
    if not sys.platform.startswith("linux"):
        print("phase 207 pipe inspection requires Linux")
        return
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            workspace = root / "workspace"
            workspace.mkdir()
            os.environ.update(REDDINGTON_AGENT_WORKSPACE=str(workspace), REDDINGTON_AGENT_SHELL="1",
                              REDDINGTON_SANDBOX_SCOPE="shared", REDDINGTON_SANDBOX_REQUIRE="none")
            try:
                with launch(test_binary(), root / "reader.sqlite", include_pid=True) as (base, server):
                    provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                    _, calls = play(base, "readergraph", [background("graph.pid")])
                    assert calls[0]["ok"] and calls[0]["result"]["exit_code"] == 0, calls
                    verify_closed(server, workspace, "graph.pid")
                    cleanup(workspace, "graph.pid")

                    SCRIPTS["readergraph"] = [background("chat.pid")]
                    thread = call(base, "/api/chat/sessions", method="POST", status=201,
                                  payload={"mode": "workflow", "workflow_id": "p53-readergraph",
                                           "title": "Shell reader"})
                    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                                method="POST", payload={"content": "Run the workflow"})
                    linked_id = turn["assistant"]["run_id"]
                    linked = call(base, f"/api/runs/{linked_id}")
                    assert linked["state"] == "succeeded", linked
                    trace = call(base, f"/api/runs/{linked_id}/agent-steps?node_id=worker")["steps"]
                    invoked = [row["output_summary_json"] for row in trace
                               if row["output_summary_json"].get("invoked") is True]
                    assert len(invoked) == 1 and invoked[0]["ok"], invoked
                    verify_closed(server, workspace, "chat.pid")
            finally:
                cleanup(workspace, "graph.pid")
                cleanup(workspace, "chat.pid")
    finally:
        mock.shutdown()
        mock.server_close()
    print("phase 207 graph and linked chat abandoned shell reader cleanup passed")


if __name__ == "__main__":
    main()
