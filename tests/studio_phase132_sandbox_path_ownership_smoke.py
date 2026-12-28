"""Root regression: a sandbox-owned alias must not confer server privileges."""

import json
import os
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase53_session_sandbox_smoke import Model, SCRIPTS, call, flow, play, provider, tool


class Script(list):
    def __init__(self, root):
        super().__init__([
            tool("fs_write", path="normal.txt", content="normal"),
            tool("fs_read", path="foreign-alias"),
            tool("fs_write", path="foreign-alias", content="bad"),
            tool("fs_write", path="foreign-dir/new.txt", content="bad"),
            tool("fs_write", path="dir-alias/new.txt", content="bad"),
            tool("fs_read", path="hard-alias"),
            tool("fs_write", path="hard-alias", content="bad"),
            tool("fs_write", path="normal-alias", content="changed"),
            tool("fs_read", path="normal.txt"),
        ])
        self.root = root
        self.previous = {item for item in (root / ".sessions").glob("run-*") if item.is_dir()}
        self.session = None

    def __getitem__(self, index):
        if index == 1 and self.session is None:
            new = {item for item in (self.root / ".sessions").glob("run-*") if item.is_dir()} - self.previous
            assert len(new) == 1, new
            self.session = session = new.pop()
            uid = session.stat().st_uid
            assert uid != 0, "requires real sandbox user isolation"
            # The server might own an operator-created file or directory in a
            # sandbox. The model's aliases are owned by the sandbox user.
            (session / "foreign.txt").write_text("operator-private")
            (session / "foreign.txt").chmod(0o600)
            (session / "foreign-dir").mkdir(mode=0o700)
            (session / "hard.txt").write_text("hard-linked")
            os.chown(session / "hard.txt", uid, uid)
            os.link(session / "hard.txt", session / "second-name")
            for name, target in [
                ("foreign-alias", "foreign.txt"), ("dir-alias", "foreign-dir"),
                ("hard-alias", "second-name"), ("normal-alias", "normal.txt"),
            ]:
                link = session / name
                link.symlink_to(session / target)
                os.lchown(link, uid, uid)
        return super().__getitem__(index)

    def verify(self, calls):
        assert len(calls) == len(self), calls
        assert calls[0]["ok"] and all(not item["ok"] for item in calls[1:7]), calls
        assert calls[7]["ok"] and calls[8]["ok"], calls
        assert calls[8]["result"]["content"] == "changed", calls
        assert "operator-private" not in json.dumps(calls), calls
        assert (self.session / "foreign.txt").read_text() == "operator-private"
        assert (self.session / "foreign-dir").stat().st_uid == 0
        assert not (self.session / "foreign-dir/new.txt").exists()
        assert (self.session / "hard.txt").read_text() == "hard-linked"


def main():
    assert os.geteuid() == 0, "run this isolated fixture as root"
    serve = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=serve.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory(dir="/var/lib") as folder:
            os.chmod(folder, 0o711)
            root = Path(folder) / "workspace"
            root.mkdir()
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            with launch(test_binary(), Path(folder) / "phase132.sqlite") as base:
                provider(base, f"http://127.0.0.1:{serve.server_address[1]}")
                assert call(base, "/api/system/health")["protection"]["sandbox"]["offered"] in {
                    "user", "namespaces",
                }
                script = Script(root)
                _, calls = play(base, "ownership132", script, sandbox="run")
                script.verify(calls)

                script = Script(root)
                SCRIPTS["chat132"] = script
                workflow_id = "p132-chat"
                call(base, "/api/workflows", method="POST", status=201, payload={
                    "expected_revision": None,
                    "workflow": flow(workflow_id, "chat132", sandbox="run"),
                })
                thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                    "mode": "workflow", "workflow_id": workflow_id, "title": "Ownership regression",
                })
                turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                            payload={"content": "Check the files"})
                run_id = turn["assistant"]["run_id"]
                trace = call(base, f"/api/runs/{run_id}/agent-steps?node_id=worker")["steps"]
                script.verify([step["output_summary_json"] for step in trace
                               if step["output_summary_json"].get("invoked") is True])
    finally:
        serve.shutdown()
        serve.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase132_sandbox_path_ownership": "passed"}))


if __name__ == "__main__":
    main()
