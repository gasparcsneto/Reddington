"""Explicit skill activation changes are recorded and rollback never changes activation."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "skills.sqlite"
        with launch(test_binary(), database) as base:
            root = "/api/studio-skills"
            path = root + "/toggle"
            first = call(base, root, method="POST", status=201,
                         payload={"id": "toggle", "name": "Toggle",
                                  "prompt_template": "Explain clearly."})
            assert first["enabled"] is True
            off = call(base, path + "/disable", method="POST", payload={})
            assert off["enabled"] is False
            assert call(base, path + "/disable", method="POST", payload={}) == off
            versions = call(base, path + "/versions")["versions"]
            assert [v["version"] for v in versions] == [2, 1], versions
            assert versions[0]["note"] == "disabled"
            assert versions[0]["author"] == "local-operator"
            assert versions[0]["snapshot"] == off
            # Simulate unavailable history storage; the toggle must not commit.
            with sqlite3.connect(database) as db:
                db.execute("CREATE TRIGGER refuse_history BEFORE INSERT ON studio_skill_versions "
                           "BEGIN SELECT RAISE(ABORT,'fixture'); END")
            call(base, path + "/enable", method="POST", payload={}, status=500)
            assert call(base, path) == off
            assert call(base, path + "/versions")["versions"] == versions
            with sqlite3.connect(database) as db:
                db.execute("DROP TRIGGER refuse_history")
            rolled = call(base, path + "/rollback", method="POST",
                          payload={"version": 1})
            assert rolled["skill"]["enabled"] is False, rolled
            on = call(base, path + "/enable", method="POST", payload={})
            assert on["enabled"] is True
            versions = call(base, path + "/versions")["versions"]
            assert [v["version"] for v in versions] == [4, 3, 2, 1], versions
            assert versions[0]["note"] == "enabled" and versions[0]["snapshot"] == on
            assert versions[1]["snapshot"]["enabled"] is False
        with launch(test_binary(), database) as base:
            assert call(base, path)["enabled"] is True
            assert call(base, path + "/versions")["versions"] == versions
    print(json.dumps({"skill_toggle_history": "passed"}))


if __name__ == "__main__":
    main()
