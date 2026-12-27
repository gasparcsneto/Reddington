"""Real Git, two isolated ACP thread directories, and a fake ACP peer."""
import json
import os
import shutil
import sqlite3
import subprocess
from pathlib import Path
from tempfile import mkdtemp

from server_harness import launch, test_binary
from studio_phase56_harness_chat_smoke import call, environment, failed, provider, restore, thread, turn


def git(path, *args):
    return subprocess.check_output(["/usr/bin/git", "-C", str(path), *args], text=True, stderr=subprocess.DEVNULL).strip()


def main():
    assert os.geteuid() == 0, "Git thread setup requires real user isolation"
    tmp = Path(mkdtemp(prefix="reddington-p113-", dir="/var/lib"))
    try:
        tmp.chmod(0o755)
        workspace = tmp / "workspace"
        workspace.mkdir()
        workspace.chmod(0o755)
        source = tmp / "source"
        source.mkdir()
        git(source, "init", "--quiet")
        (source / "seed.txt").write_text("approved seed\n")
        git(source, "add", "seed.txt")
        git(source, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-m", "seed")
        revision = git(source, "rev-parse", "HEAD")
        bundle = tmp / "approved.bundle"
        git(source, "bundle", "create", str(bundle), "HEAD")
        bundle.chmod(0o644)
        original_bundle = bundle.read_bytes()
        fixture = tmp / "fixture.py"
        shutil.copy(Path(__file__).with_name("fake_git_acp.py"), fixture)
        fixture.chmod(0o755)
        config = tmp / "harnesses.json"
        def harness(name, revision):
            return {"id": name, "name": name, "command": ["/usr/bin/python3", str(fixture)],
                    "repository": {"bundle": str(bundle), "commit": revision}}
        config.write_text(json.dumps({"harnesses": [harness("git", revision), harness("bad", "0" * 40)]}))
        config.chmod(0o600)
        database = tmp / "studio.db"
        saved = environment(tmp, config, workspace)
        try:
            with launch(test_binary(), database) as base:
                listed = call(base, "/api/harnesses")
                assert str(bundle) not in json.dumps(listed), listed
                assert all(h["git_project"] for h in listed["harnesses"]), listed
                provider(base, "git-provider", "git")
                provider(base, "bad-provider", "bad")
                first, second = thread(base, "git-provider"), thread(base, "git-provider")
                stream, _, first_reply = turn(base, first, "WRITE")
                assert "cwd-match:True" in first_reply and "edited:True" in first_reply and "remote:False" in first_reply, first_reply
                assert f"branch:reddington-chat-{first[5:]}" in first_reply, first_reply
                assert f"head:{revision}" not in first_reply, first_reply
                _, _, other_reply = turn(base, second, "READ")
                assert "cwd-match:True" in other_reply and "edited:False" in other_reply and f"head:{revision}" in other_reply, other_reply
                assert f"branch:reddington-chat-{second[5:]}" in other_reply, other_reply
                assert "remote:False" in other_reply
                state = call(base, f"/api/chat/sessions/{first}/harness")
                assert state["git_project"]["state"] == "ready" and str(bundle) not in json.dumps(state), state
                assert stream.named("harness")[0]["git_branch"] == state["git_project"]["branch"]
                bad = thread(base, "bad-provider")
                assert "Git project setup failed" in failed(base, bad, "READ")
                bad_state = call(base, f"/api/chat/sessions/{bad}/harness")
                assert bad_state["git_project"]["state"] == "preparation_failed_or_running", bad_state
                assert "preparation failed" in failed(base, bad, "READ")
                call(base, f"/api/sandboxes/{bad}", method="DELETE")
                assert call(base, f"/api/chat/sessions/{bad}/harness")["git_project"] is None
                unsafe = thread(base, "git-provider")
                bundle.chmod(0o666)
                try:
                    rejected = failed(base, unsafe, "READ")
                    assert "root-owned regular file" in rejected and str(bundle) not in rejected, rejected
                finally:
                    bundle.chmod(0o644)
                call(base, f"/api/sandboxes/{unsafe}", method="DELETE")

            with launch(test_binary(), database) as base:
                stream, _, recovered = turn(base, first, "READ")
                assert "edited:True" in recovered and "cwd-match:True" in recovered, recovered
                assert stream.named("session")[0]["resumed"], stream.events
                turn(base, second, "BREAK")
                assert "not an independent directory" in failed(base, second, "READ")
                call(base, f"/api/sandboxes/{second}", method="DELETE")
                stream, _, reset = turn(base, second, "READ")
                assert "edited:False" in reset and f"head:{revision}" in reset, reset
                assert not stream.named("session")[0]["resumed"], stream.events
                assert bundle.read_bytes() == original_bundle
                assert not (source / "local.txt").exists()
                assert git(source, "rev-parse", "HEAD") == revision
                with sqlite3.connect(database) as connection:
                    assert connection.execute("PRAGMA user_version").fetchone()[0] == 72
                    assert connection.execute("SELECT COUNT(*) FROM chat_git_projects").fetchone()[0] == 2
        finally:
            restore(saved)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(json.dumps({"studio_phase113_git_threads": "passed"}))


if __name__ == "__main__":
    main()
