"""Native text writes enforce the final append size and credential-shaped boundary."""
import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool

LIMIT = 256 * 1024
PREFIX = "sk-"
SUFFIX = "p6Q7" * 6


def script():
    return [
        tool("fs_write", path="large.txt", content="extra", append=True),
        tool("fs_write", path="split.txt", content=PREFIX),
        tool("fs_write", path="split.txt", content=SUFFIX, append=True),
        tool("fs_write", path="alias.txt", content="bad"),
        tool("fs_write", path="normal.txt", content="normal"),
        tool("fs_write", path="normal.txt", content=" append", append=True),
    ]


def verify(root, calls):
    assert [item["ok"] for item in calls] == [False, True, False, False, True, True], calls
    assert (root / "large.txt").stat().st_size == LIMIT
    assert (root / "split.txt").read_text() == PREFIX
    assert (root / "original.txt").read_text() == "keep"
    assert (root / "normal.txt").read_text() == "normal append"


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder) / "workspace"
            root.mkdir()
            (root / "large.txt").write_text("a" * LIMIT)
            (root / "original.txt").write_text("keep")
            os.link(root / "original.txt", root / "alias.txt")
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase139.sqlite") as base:
                provider(base, f"http://127.0.0.1:{server.server_address[1]}")
                _, calls = play(base, "p139_write", script(), sandbox="shared")
                verify(root, calls)
                SCRIPTS["p139_chat"] = script()
                call(base, "/api/workflows", method="POST", status=201, payload={
                    "expected_revision": None,
                    "workflow": flow("p139_chat", "p139_chat", sandbox="shared"),
                })
                thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                    "mode": "workflow", "workflow_id": "p139_chat", "title": "Write bound regression",
                })
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                            method="POST", payload={"content": "Check file writes"})
                run_id = turn["assistant"]["run_id"]
                trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
                verify(root, [row["output_summary_json"] for row in trace
                              if row["output_summary_json"].get("invoked") is True])
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase139_file_write_bounds": "passed"}))


if __name__ == "__main__":
    main()
