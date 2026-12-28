"""Bounded file listings omit inaccessible session and dedicated-UID entries."""
import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool


class OwnedList(list):
    def __init__(self, root):
        super().__init__([
            tool("fs_write", path="normal.txt", content="normal"),
            tool("fs_list", path="."),
        ])
        self.root = root
        self.previous = {item for item in (root / ".sessions").glob("run-*") if item.is_dir()}
        self.planted = False

    def __getitem__(self, index):
        if index == 1 and not self.planted:
            sessions = {item for item in (self.root / ".sessions").glob("run-*") if item.is_dir()} - self.previous
            assert len(sessions) == 1, sessions
            session = sessions.pop()
            uid = session.stat().st_uid
            assert uid != 0
            (session / "operator-file").write_text("private")
            (session / "operator-dir").mkdir(mode=0o700)
            (session / "operator-alias").symlink_to(session / "operator-file")
            os.lchown(session / "operator-alias", uid, uid)
            self.planted = True
        return super().__getitem__(index)


def names(calls):
    last = calls[-1]
    assert last["ok"], calls
    return {entry["name"] for entry in last["result"]["entries"]}


def graph_and_chat(base, name, script, sandbox, verify):
    _, calls = play(base, name, script(), sandbox=sandbox)
    verify(calls)
    key = name + "_chat"
    SCRIPTS[key] = script()
    call(base, "/api/workflows", method="POST", status=201, payload={
        "expected_revision": None, "workflow": flow(key, key, sandbox=sandbox),
    })
    thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": key, "title": "File listing regression",
    })
    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages",
                method="POST", payload={"content": "List accessible files"})
    run_id = turn["assistant"]["run_id"]
    trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
    verify([row["output_summary_json"] for row in trace
            if row["output_summary_json"].get("invoked") is True])


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory(dir="/var/lib" if os.geteuid() == 0 else None) as folder:
            os.chmod(folder, 0o711)
            root = Path(folder) / "workspace"
            root.mkdir()
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase138.sqlite") as base:
                provider(base, f"http://127.0.0.1:{server.server_address[1]}")
                run, calls = play(base, "p138_private", [
                    tool("fs_write", path="private.txt", content="private"),
                ], sandbox="run")
                assert calls[0]["ok"], calls
                (root / "hidden-alias").symlink_to(root / ".sessions" / f"run-{run}")
                (root / "visible.txt").write_text("public")
                (root / "visible-alias").symlink_to(root / "visible.txt")
                graph_and_chat(base, "p138_shared", lambda: [tool("fs_list", path=".")],
                               "shared", lambda calls: assert_names(calls, {"visible.txt", "visible-alias"}))
                if os.geteuid() == 0:
                    graph_and_chat(base, "p138_owned", lambda: OwnedList(root), "run",
                                   lambda calls: assert_names(calls, {"normal.txt"}))
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase138_bounded_file_listing": "passed"}))


def assert_names(calls, expected):
    found = names(calls)
    assert found == expected, (found, expected)


if __name__ == "__main__":
    main()
