"""A reserved sandbox UID must not report successful cleanup if still occupied.

A root-owned test parent retains a deliberately unreaped child of the exact
sandbox UID. The child is already a zombie; it cannot execute, but its UID
occupancy must not be reported as confirmed clear. The parent reaps it.
"""
import concurrent.futures
import os
import subprocess
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, play, provider, tool


def command(label):
    return tool("shell_run", command=f"touch ready-{label}; "
                f"while [ ! -e release-{label} ]; do sleep 0.05; done; printf finished",
                timeout_s=20)


def wait_until(predicate, seconds=8):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.03)
    raise AssertionError("fixture did not reach its expected state")


def hold_uid(base, workspace, label, future):
    marker = wait_until(lambda: next(iter((workspace / ".sessions").glob(f"run-*/ready-{label}")), None))
    session = marker.parent
    row = next(item for item in call(base, "/api/sandboxes")["sandboxes"]
               if item["session_key"] == session.name)
    uid = row["uid"]
    assert row["level"] in {"user", "namespaces"} and uid >= 10000, row
    # The process is our child, not a server child. Holding the Popen object
    # and not polling/waiting keeps this one exited child unreaped.
    child = subprocess.Popen(["/usr/bin/setpriv", f"--reuid={uid}", f"--regid={uid}",
                              "--clear-groups", "/bin/true"])
    try:
        status = Path(f"/proc/{child.pid}/status")
        wait_until(lambda: "State:\tZ" in status.read_text())
        actual_uid = next(line for line in status.read_text().splitlines() if line.startswith("Uid:"))
        assert str(uid) in actual_uid.split()[1:], actual_uid
        (session / f"release-{label}").touch()
        return future.result(timeout=40)
    finally:
        (session / f"release-{label}").touch()
        child.wait(timeout=5)


def check_tool(result):
    assert not result["ok"], result
    assert "sandbox process cleanup could not be confirmed" in result["result"]["error"], result


def main():
    assert os.geteuid() == 0, "phase 208 requires a root runner with dedicated sandbox UIDs"
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory(dir="/var/lib") as tmp:
            root = Path(tmp)
            root.chmod(0o711)
            workspace = root / "workspace"
            workspace.mkdir(mode=0o755)
            os.environ.update(REDDINGTON_AGENT_WORKSPACE=str(workspace), REDDINGTON_AGENT_SHELL="1",
                              REDDINGTON_SANDBOX_SCOPE="shared", REDDINGTON_SANDBOX_REQUIRE="user")
            with launch(test_binary(), root / "cleanup.sqlite") as base:
                provider(base, f"http://127.0.0.1:{mock.server_address[1]}")
                with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
                    graph = pool.submit(play, base, "cleanup", [command("graph")], sandbox="run")
                    _, invoked = hold_uid(base, workspace, "graph", graph)
                    check_tool(invoked[0])

                    SCRIPTS["cleanup"] = [command("chat")]
                    thread = call(base, "/api/chat/sessions", method="POST", status=201,
                                  payload={"mode": "workflow", "workflow_id": "p53-cleanup",
                                           "title": "Cleanup confirmation"})
                    chat = pool.submit(call, base, f"/api/chat/sessions/{thread['id']}/messages",
                                       method="POST", payload={"content": "Run the workflow"})
                    turn = hold_uid(base, workspace, "chat", chat)
                    linked_id = turn["assistant"]["run_id"]
                    trace = call(base, f"/api/runs/{linked_id}/agent-steps?node_id=worker")["steps"]
                    invoked = [row["output_summary_json"] for row in trace
                               if row["output_summary_json"].get("invoked") is True]
                    assert len(invoked) == 1, invoked
                    check_tool(invoked[0])

                # Once the controlled zombie was reaped, a fresh run's
                # normal command still returns genuine success.
                _, invoked = play(base, "normalcleanup", [tool("shell_run", command="printf normal")],
                                  sandbox="run")
                assert invoked[0]["ok"] and invoked[0]["result"]["stdout"] == "normal", invoked
    finally:
        mock.shutdown()
        mock.server_close()
    print("phase 208 uncertain cleanup is not successful on graph or linked chat")


if __name__ == "__main__":
    main()
