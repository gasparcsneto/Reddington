"""An exact native file patch in graph and linked chat, including root sandboxes."""

import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool


def check(calls, root, run_id):
    assert len(calls) == 6, calls
    assert calls[0]["ok"], calls
    assert not calls[1]["ok"] and not calls[2]["ok"], calls
    assert calls[3]["ok"] and calls[3]["result"]["replacements"] == 1, calls
    assert not calls[4]["ok"] and calls[5]["ok"], calls
    # The stored agent trace trims surrounding whitespace; the file itself
    # must retain the exact newline, checked independently below.
    assert calls[5]["result"]["content"] == "aaa\nsafe", calls
    folder = root / ".sessions" / f"run-{run_id}"
    path = folder / "notes.txt"
    assert path.read_text() == "aaa\nsafe\n"
    assert path.stat().st_uid == folder.stat().st_uid
    assert not list(folder.glob(".reddington-patch-*"))


def main():
    root_mode = os.geteuid() == 0
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    key = "sk-" + "f6G2" * 6
    try:
        with TemporaryDirectory(dir="/var/lib" if root_mode else None) as folder:
            os.chmod(folder, 0o711)
            root = Path(folder) / "workspace"
            root.mkdir()
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase134.sqlite") as base:
                provider(base, f"http://127.0.0.1:{server.server_address[1]}")
                catalog = {item["id"]: item for item in call(base, "/api/agent-tools")["tools"]}
                assert catalog["fs_patch"]["effect"] == "write"
                if root_mode:
                    assert call(base, "/api/system/health")["protection"]["sandbox"]["offered"] in {
                        "user", "namespaces",
                    }
                tools = ["fs_write", "fs_patch", "fs_read"]
                script = [
                    tool("fs_write", path="notes.txt", content="aaa\nunique\n"),
                    tool("fs_patch", path="notes.txt", old="aa", new="bad"),
                    tool("fs_patch", path="notes.txt", old="absent", new="bad"),
                    tool("fs_patch", path="notes.txt", old="unique", new="safe"),
                    tool("fs_patch", path="notes.txt", old="safe", new=key),
                    tool("fs_read", path="notes.txt"),
                ]
                run_id, calls = play(base, "patch134", script, sandbox="run", allowed_tools=tools)
                check(calls, root, run_id)
                assert key[3:] not in json.dumps(calls)

                SCRIPTS["chat134"] = script
                workflow_id = "p134-chat"
                call(base, "/api/workflows", method="POST", status=201, payload={
                    "expected_revision": None,
                    "workflow": flow(workflow_id, "chat134", sandbox="run", allowed_tools=tools),
                })
                thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                    "mode": "workflow", "workflow_id": workflow_id, "title": "Literal file patch",
                })
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                            method="POST", payload={"content": "Patch the file"})
                run_id = turn["assistant"]["run_id"]
                trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
                calls = [step["output_summary_json"] for step in trace
                         if step["output_summary_json"].get("invoked") is True]
                check(calls, root, run_id)
                assert key[3:] not in json.dumps(calls)
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase134_literal_patch": "passed", "root": root_mode}))


if __name__ == "__main__":
    main()
