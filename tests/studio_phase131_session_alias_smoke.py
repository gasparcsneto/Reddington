"""Shared agent file tools must not reach another run via a symbolic alias."""

import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool


def check(calls, marker):
    assert len(calls) == 6, calls
    assert all(not item["ok"] for item in calls[:5]), calls
    assert calls[5]["ok"] and calls[5]["result"]["content"] == "ordinary", calls
    assert marker not in json.dumps(calls), calls


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    marker = "another-run-private-note"
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory() as folder:
            os.chmod(folder, 0o711)
            root = Path(folder) / "workspace"
            root.mkdir()
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase131.sqlite") as base:
                provider(base, f"http://127.0.0.1:{server.server_address[1]}")
                first, calls = play(base, "private131", [
                    tool("fs_write", path="note.txt", content=marker),
                ], sandbox="run")
                assert calls[0]["ok"], calls
                private = root / ".sessions" / f"run-{first}"
                (root / "alias").symlink_to(private, target_is_directory=True)
                (root / "alias-note").symlink_to(private / "note.txt")
                (root / "ordinary.txt").write_text("ordinary")
                (root / "ordinary-alias").symlink_to(root / "ordinary.txt")
                script = [
                    tool("fs_read", path="alias/note.txt"),
                    tool("fs_read", path="alias-note"),
                    tool("fs_list", path="alias"),
                    tool("fs_write", path="alias/new.txt", content="bad"),
                    tool("fs_write", path="alias-note", content="bad"),
                    tool("fs_read", path="ordinary-alias"),
                ]
                _, calls = play(base, "shared131", script, sandbox="shared")
                check(calls, marker)

                SCRIPTS["chat131"] = script
                workflow_id = "p131-chat"
                call(base, "/api/workflows", method="POST", status=201, payload={
                    "expected_revision": None,
                    "workflow": flow(workflow_id, "chat131", sandbox="shared"),
                })
                thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                    "mode": "workflow", "workflow_id": workflow_id, "title": "Alias regression",
                })
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                            method="POST", payload={"content": "Check the files"})
                run_id = turn["assistant"]["run_id"]
                trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
                check([step["output_summary_json"] for step in trace
                       if step["output_summary_json"].get("invoked") is True], marker)
                assert (private / "note.txt").read_text() == marker
                assert not (private / "new.txt").exists()
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase131_session_alias": "passed"}))


if __name__ == "__main__":
    main()
