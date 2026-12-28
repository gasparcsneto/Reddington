"""Bounded recursive content search through native agent graph and linked chat."""
import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool


class OwnedGrep(list):
    def __init__(self, root):
        super().__init__([
            tool("fs_write", path="sub/normal-match.txt", content="needle normal"),
            tool("fs_grep", path=".", query="needle"),
        ])
        self.root = root
        self.previous = {p for p in (root / ".sessions").glob("run-*") if p.is_dir()}
        self.planted = False

    def __getitem__(self, index):
        if index == 1 and not self.planted:
            sessions = {p for p in (self.root / ".sessions").glob("run-*") if p.is_dir()} - self.previous
            assert len(sessions) == 1, sessions
            session = sessions.pop()
            uid = session.stat().st_uid
            assert uid != 0
            (session / "operator-match").write_text("needle private")
            (session / "operator-dir").mkdir(mode=0o700)
            (session / "operator-dir/private-match").write_text("needle private")
            (session / "match-alias").symlink_to(session / "operator-dir")
            os.lchown(session / "match-alias", uid, uid)
            self.planted = True
        return super().__getitem__(index)


def verify(calls, expected, rejected=False):
    index = 0 if rejected else -1
    result = calls[index]
    assert result["ok"], calls
    assert result["result"]["matches"] == expected, calls
    assert result["result"]["truncated"] is False, calls
    assert "file-content-sentinel" not in json.dumps(calls)
    if rejected:
        assert len(calls) == 3 and not calls[1]["ok"] and not calls[2]["ok"], calls


def graph_and_chat(base, name, script, sandbox, expected, rejected=False):
    allowed = ["fs_grep", "fs_write"]
    _, calls = play(base, name, script(), sandbox=sandbox, allowed_tools=allowed)
    verify(calls, expected, rejected)
    key = name + "_chat"
    SCRIPTS[key] = script()
    call(base, "/api/workflows", method="POST", status=201, payload={
        "expected_revision": None,
        "workflow": flow(key, key, sandbox=sandbox, allowed_tools=allowed),
    })
    thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": key,
    })
    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                payload={"content": "Find text locations"})
    trace = call(base, f"/api/runs/{turn['assistant']['run_id']}/agent-steps?node_id=worker")["steps"]
    calls = [row["output_summary_json"] for row in trace
             if row["output_summary_json"].get("invoked") is True]
    verify(calls, expected, rejected)


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory(dir="/var/lib" if os.geteuid() == 0 else None) as folder:
            os.chmod(folder, 0o711)
            root = Path(folder) / "workspace"
            root.mkdir()
            (root / "sub").mkdir()
            (root / "sub/visible-match.txt").write_text("needle file-content-sentinel\nother\nneedle")
            (root / "match-root.txt").write_text("needle file-content-sentinel\nother\nneedle")
            (root / ".sessions").mkdir()
            (root / ".sessions/private-match").write_text("needle private")
            (root / "match-alias").symlink_to(root / ".sessions")
            (root / "sub-alias").symlink_to(root / "sub")
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase176.sqlite") as base:
                provider(base, f"http://127.0.0.1:{server.server_address[1]}")
                catalog = {item["id"]: item for item in call(base, "/api/agent-tools")["tools"]}
                assert catalog["fs_grep"]["effect"] == "read"
                graph_and_chat(base, "p176_shared", lambda: [
                    tool("fs_grep", path=".", query="needle"),
                    tool("fs_grep", path="../", query="needle"),
                    tool("fs_grep", path="sub-alias", query="needle"),
                ], "shared", [{"path": "match-root.txt", "line": 1}, {"path": "match-root.txt", "line": 3},
                               {"path": "sub/visible-match.txt", "line": 1}, {"path": "sub/visible-match.txt", "line": 3}], True)
                if os.geteuid() == 0:
                    graph_and_chat(base, "p176_owned", lambda: OwnedGrep(root), "run",
                                   [{"path": "sub/normal-match.txt", "line": 1}])
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase176_bounded_content_search": "passed"}))


if __name__ == "__main__":
    main()
