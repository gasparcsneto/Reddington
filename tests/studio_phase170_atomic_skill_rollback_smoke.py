"""Rollback must preserve both content and history when history storage refuses a write."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call


def main():
    with TemporaryDirectory() as tmp:
        db_path = Path(tmp) / "phase170.sqlite"
        root = "/api/studio-skills"
        path = root + "/atomic-restore"
        with launch(test_binary(), db_path) as base:
            call(base, root, method="POST", status=201, payload={
                "id": "atomic-restore", "name": "Atomic restore",
                "prompt_template": "First instructions.",
            })
            call(base, path, method="PUT", payload={
                "name": "Atomic restore", "prompt_template": "New instructions.",
                "enabled": True,
            })
            current = call(base, path + "/disable", method="POST", payload={})
            assert current["prompt_template"] == "New instructions." and not current["enabled"]
            history = call(base, path + "/versions")["versions"]
            assert [v["version"] for v in history] == [3, 2, 1], history
            with sqlite3.connect(db_path) as conn:
                conn.execute("CREATE TRIGGER refuse_rollback_history BEFORE INSERT ON studio_skill_versions "
                             "BEGIN SELECT RAISE(ABORT,'fixture'); END")
            call(base, path + "/rollback", method="POST", payload={"version": 1}, status=500)
            assert call(base, path) == current
            assert call(base, path + "/versions")["versions"] == history
            with sqlite3.connect(db_path) as conn:
                conn.execute("DROP TRIGGER refuse_rollback_history")
            result = call(base, path + "/rollback", method="POST", payload={"version": 1})
            restored = result["skill"]
            assert restored["prompt_template"] == "First instructions." and not restored["enabled"]
            history = call(base, path + "/versions")["versions"]
            assert [v["version"] for v in history] == [4, 3, 2, 1]
            assert history[0]["note"] == "rollback to v1" and history[0]["snapshot"] == restored
        with launch(test_binary(), db_path) as base:
            assert call(base, path) == restored
            assert call(base, path + "/versions")["versions"] == history
    print(json.dumps({"studio_phase170_atomic_skill_rollback": "passed"}))


if __name__ == "__main__":
    main()
