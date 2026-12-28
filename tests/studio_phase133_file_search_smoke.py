"""Literal agent file search through the visual graph and linked chat."""

import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool


def verify(calls):
    assert len(calls) == 5, calls
    assert calls[0]["ok"] and calls[0]["result"]["lines"] == [2, 4], calls
    assert calls[0]["result"]["truncated"] is False
    assert calls[1]["ok"] and calls[1]["result"]["lines"] == list(range(1, 101)), calls
    assert calls[1]["result"]["truncated"] is True
    assert calls[2]["ok"] and calls[2]["result"]["lines"] == [2], calls
    assert not calls[3]["ok"] and not calls[4]["ok"], calls
    assert "file-text-not-returned" not in json.dumps(calls)


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder) / "workspace"
            root.mkdir()
            (root / "notes.txt").write_text("file-text-not-returned\nmatch [a]\nMatch [a]\nmatch [a]\n")
            (root / "many.txt").write_text("match\n" * 101)
            (root / "late.txt").write_text("x" * 30000 + "\nmatch\n")
            (root / ".sessions").mkdir()
            (root / ".sessions/private.txt").write_text("match\n")
            (root / "private-alias").symlink_to(root / ".sessions/private.txt")
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase133.sqlite") as base:
                provider(base, f"http://127.0.0.1:{server.server_address[1]}")
                catalog = {item["id"]: item for item in call(base, "/api/agent-tools")["tools"]}
                assert catalog["fs_search"]["effect"] == "read"
                script = [
                    tool("fs_search", path="notes.txt", query="match [a]"),
                    tool("fs_search", path="many.txt", query="match"),
                    tool("fs_search", path="late.txt", query="match"),
                    tool("fs_search", path="../outside.txt", query="match"),
                    tool("fs_search", path="private-alias", query="match"),
                ]
                _, calls = play(base, "search133", script, sandbox="shared",
                                allowed_tools=["fs_search"])
                verify(calls)

                SCRIPTS["chat133"] = script
                workflow_id = "p133-chat"
                call(base, "/api/workflows", method="POST", status=201, payload={
                    "expected_revision": None,
                    "workflow": flow(workflow_id, "chat133", sandbox="shared",
                                     allowed_tools=["fs_search"]),
                })
                thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                    "mode": "workflow", "workflow_id": workflow_id, "title": "Literal file search",
                })
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                            payload={"content": "Find the matches"})
                trace = call(base, f"/api/runs/{turn['assistant']['run_id']}/agent-steps?node_id=worker")["steps"]
                verify([step["output_summary_json"] for step in trace
                        if step["output_summary_json"].get("invoked") is True])
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase133_file_search": "passed"}))


if __name__ == "__main__":
    main()
