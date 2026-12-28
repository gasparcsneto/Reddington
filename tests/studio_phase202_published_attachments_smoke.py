"""A token-protected published chat stores a bounded attachment on invocation."""
import json
import os
import sqlite3
import subprocess
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call, new_member
from studio_phase60_stop_and_respond_smoke import chain, step, transform
from studio_phase156_webhook_files_smoke import post_form, answered_unread, form
from studio_phase156_held_files_smoke import Slow, until, vault, rows, write

TOKEN = "attachment-caller"
WORKSPACE = "p202-workspace"
SLUG = "p202-chat"


def parts(payload=None, name="notes.txt", content=b"attachment body"):
    return [
        ("payload", None, None, json.dumps(payload or {"prompt": "read"}).encode()),
        ("files", name, "application/pdf", content),
    ]


def counts(database):
    with sqlite3.connect(database) as conn:
        return (
            conn.execute("SELECT COUNT(*) FROM runs").fetchone()[0],
            conn.execute("SELECT COUNT(*) FROM workspace_files").fetchone()[0],
            conn.execute("SELECT COUNT(*) FROM file_receipts").fetchone()[0],
        )


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        database = root / "app.sqlite"
        entry, owner_key = new_member(binary, "p202-owner", "owner")
        auth = root / "auth.json"
        auth.touch(mode=0o600)
        auth.write_text(json.dumps([entry]))
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        os.environ["P202_APP_TOKEN"] = TOKEN
        try:
            with launch(binary, database) as base:
                owner = call(base, "/api/session", method="POST",
                             payload={"id": "p202-owner", "token": owner_key})["token"]
                call(base, "/api/workspaces", token=owner, method="POST", status=201,
                     payload={"id": WORKSPACE, "name": "Attachments"})
                for slug, protected in ((SLUG, True), ("p202-open", False)):
                    flow = chain(slug, [transform("answer", operation="template",
                                                  output_field="reply", template="{{input.file_id}}")])
                    call(base, f"/api/workflows?workspace_id={WORKSPACE}", method="POST", token=owner,
                         status=201, payload={"workflow": flow, "expected_revision": None})
                    draft = {"slug": slug, "title": slug, "mode": "chat", "workspace_id": WORKSPACE}
                    if protected:
                        draft["auth_env_var"] = "P202_APP_TOKEN"
                    call(base, f"/api/workflows/{slug}/publish", method="POST", token=owner,
                         status=201, payload=draft)
                route = f"/api/run/{SLUG}/with-files"
                proof = {"Authorization": f"Bearer {TOKEN}"}
                before = counts(database)
                call(base, "/api/files/upload", method="POST", token=TOKEN, status=401,
                     payload={"filename": "not.txt", "content_base64": "eA=="})
                for path, headers, multipart_parts, expected in (
                    (route, {}, parts(), 401),
                    (route, {"Authorization": "Bearer wrong"}, parts(), 401),
                    ("/api/run/p202-open/with-files", proof, parts(), 401),
                    (route, {**proof, "Idempotency-Key": "retry"}, parts(), 400),
                    (route, proof, parts({"file_id": "not-mine"}), 400),
                    (route, proof, parts(name="notes.pdf"), 400),
                    (route, proof, parts(content=b"\xff"), 400),
                    (route, proof, parts(content=b"x" * (256 * 1024 + 1)), 400),
                ):
                    status, reply, _ = post_form(base, path, multipart_parts, headers=headers)
                    assert status == expected, (status, expected, reply)
                    assert counts(database) == before
                # The actual route refuses before reading an unauthorized body.
                unread = answered_unread(base, route, {"Content-Type": "multipart/form-data; boundary=p202"}, 2)
                assert unread is not None and "401" in str(unread), unread
                body, kind = form(parts())
                slow = Slow(base, route, body, kind, headers=proof)
                until(lambda: call(base, "/api/system/health", token=owner)["protection"]["held_files"]["webhook_calls_in_memory"] == 1,
                      "the attachment body was not admitted")
                write(database, "UPDATE published_apps SET enabled=0 WHERE slug=?", SLUG)
                status, reply, _ = slow.finish()
                assert status == 404, (status, reply)
                write(database, "UPDATE published_apps SET enabled=1 WHERE slug=?", SLUG)
                assert counts(database) == before
                status, reply, _ = post_form(base, route, parts(), headers=proof)
                assert status == 200 and reply["ok"], (status, reply)
                view = call(base, f"/api/runs/{reply['run_id']}", token=owner)
                output = step(view, "start")["output"]
                file_id = output["file_id"]
                assert reply["output"] == file_id
                assert output["attachments"][0]["file_id"] == file_id
                assert output["attachments"][0]["mime_type"] == "text/plain"
                with sqlite3.connect(database) as conn:
                    row = conn.execute("SELECT workspace_id, extracted_text, safe_relpath FROM workspace_files WHERE id=?", (file_id,)).fetchone()
                    assert row[:2] == (WORKSPACE, "attachment body"), row
                    assert not conn.execute("SELECT 1 FROM file_receipts WHERE file_id=?", (file_id,)).fetchone()
                assert counts(database) == (before[0] + 1, before[1] + 1, before[2])
                # Plain JSON stays compatible and cannot create a File Vault row.
                call(base, f"/api/run/{SLUG}", method="POST", token=TOKEN, payload={"prompt": "no files"})
                assert counts(database)[1:] == (before[1] + 1, before[2])
                before_browser = counts(database)
                subprocess.run(
                    ["node", str(Path(__file__).resolve().parent / "e2e/phase202_published_attachments.cjs")],
                    check=True, timeout=90, env={**os.environ, "P202_BASE": base},
                )
                assert counts(database) == (before_browser[0] + 1, before_browser[1] + 1, before_browser[2])
                # Failure before a run exists leaves an orphan receipt.
                before_failure = counts(database)
                write(database, "CREATE TRIGGER p202_refuse_run BEFORE INSERT ON runs BEGIN SELECT RAISE(ABORT, 'test refusal'); END")
                status, reply, _ = post_form(base, route, parts(name="orphan.txt"), headers=proof)
                assert status == 500, (status, reply)
                assert counts(database) == (before_failure[0], before_failure[1] + 1, before_failure[2] + 1)
                write(database, "DROP TRIGGER p202_refuse_run")
                # Failure setting the source happens AFTER the run is queued.
                write(database, "CREATE TRIGGER p202_refuse_source BEFORE UPDATE OF trigger_source ON runs BEGIN SELECT RAISE(ABORT, 'test refusal'); END")
                status, reply, _ = post_form(base, route, parts(name="taken.txt"), headers=proof)
                assert status == 500, (status, reply)
                assert counts(database) == (before_failure[0] + 1, before_failure[1] + 2, before_failure[2] + 2)
                write(database, "DROP TRIGGER p202_refuse_source")
                orphan, taken = [rows(database, "SELECT id FROM workspace_files WHERE filename=?", name)[0][0]
                                 for name in ("orphan.txt", "taken.txt")]
                assert (WORKSPACE, orphan) in vault(database) and (WORKSPACE, taken) in vault(database)
            # Age the receipts as a service restart after the recovery grace
            # interval. Retain the run-bearing file; remove only its orphan.
            write(database, "UPDATE file_receipts SET created_at=?", int(time.time() * 1000) - 11 * 60 * 1000)
            with launch(binary, database) as base:
                until(lambda: counts(database)[2] == 0, "receipt recovery did not finish")
                assert (WORKSPACE, orphan) not in vault(database)
                assert (WORKSPACE, taken) in vault(database)
        finally:
            os.environ.pop("P202_APP_TOKEN", None)
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
    print("phase 202 authenticated published chat attachment, graph and vault passed")


if __name__ == "__main__":
    main()
