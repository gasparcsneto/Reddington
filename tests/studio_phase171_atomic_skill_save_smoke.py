"""Skill create and edit must not commit without their history rows."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call


def history_failure(db_path, on):
    with sqlite3.connect(db_path) as conn:
        if on:
            conn.execute("CREATE TRIGGER refuse_save_history BEFORE INSERT ON studio_skill_versions "
                         "BEGIN SELECT RAISE(ABORT,'fixture'); END")
        else:
            conn.execute("DROP TRIGGER refuse_save_history")


def main():
    with TemporaryDirectory() as tmp:
        db_path = Path(tmp) / "phase171.sqlite"
        root = "/api/studio-skills"
        path = root + "/atomic-save"
        first = {"id": "atomic-save", "name": "Atomic save",
                 "prompt_template": "First instructions."}
        change = {"name": "Atomic save", "prompt_template": "Changed instructions.", "enabled": True}
        with launch(test_binary(), db_path) as base:
            history_failure(db_path, True)
            call(base, root, method="POST", payload=first, status=500)
            call(base, path, status=404)
            with sqlite3.connect(db_path) as conn:
                assert conn.execute("SELECT COUNT(*) FROM studio_skill_versions WHERE skill_id=?",
                                    ("atomic-save",)).fetchone()[0] == 0
            history_failure(db_path, False)
            saved = call(base, root, method="POST", payload=first, status=201)
            assert saved["enabled"] is True
            current = call(base, path + "/disable", method="POST", payload={})
            history = call(base, path + "/versions")["versions"]
            assert len(history) == 2 and history[0]["snapshot"] == current
            history_failure(db_path, True)
            for endpoint in (path, path + "/content"):
                call(base, endpoint, method="PUT", payload=change, status=500)
                assert call(base, path) == current
                assert call(base, path + "/versions")["versions"] == history
            history_failure(db_path, False)
            edited = call(base, path + "/content", method="PUT", payload=change)
            assert edited["prompt_template"] == "Changed instructions." and not edited["enabled"]
            explicit = call(base, path, method="PUT", payload=change)
            assert explicit["enabled"] is True
            history = call(base, path + "/versions")["versions"]
            assert [v["version"] for v in history] == [4, 3, 2, 1]
            assert history[0]["snapshot"] == explicit and history[1]["snapshot"] == edited
        with launch(test_binary(), db_path) as base:
            assert call(base, path) == explicit
            assert call(base, path + "/versions")["versions"] == history
    print(json.dumps({"studio_phase171_atomic_skill_save": "passed"}))


if __name__ == "__main__":
    main()
