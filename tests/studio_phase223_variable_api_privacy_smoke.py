"""Legacy sensitive variable rows stay masked in the public variable API."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

LEGACY = "buried-value"


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p223.sqlite"
        with launch(test_binary(), database) as base:
            with sqlite3.connect(database) as conn:
                conn.executemany(
                    "INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
                    [("old", "LEGACY_SECRET", LEGACY, "old record"),
                     ("copy", "OTHER", "prefix " + LEGACY, "copy"),
                     ("safe", "NAME", "Alice", "ordinary")],
                )
            listed = call(base, "/api/variables")
            assert LEGACY not in json.dumps(listed), listed
            by_id = {row["id"]: row for row in listed}
            assert by_id["old"]["redacted"] and by_id["copy"]["redacted"]
            assert by_id["old"]["value"] == by_id["copy"]["value"] == "***"
            assert by_id["safe"]["value"] == "Alice" and not by_id["safe"]["redacted"]
            read = call(base, "/api/variables/old")
            assert read["redacted"] and LEGACY not in json.dumps(read), read
            for field in ("value", "description"):
                body = {"id": "new", "key": "NEW", "value": "ordinary", "description": ""}
                body[field] = "prefix " + LEGACY
                call(base, "/api/variables", method="POST", status=400, payload=body)
            assert len(call(base, "/api/variables")) == 3
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT value FROM workspace_variables WHERE id='old'").fetchone()[0] == LEGACY
            workflow = chain("p223-vars", [
                transform("compose", operation="template", output_field="reply",
                          template="Hello {{vars.NAME}}"),
            ])
            save(base, workflow)
            run = run_to_end(base, workflow["id"], {})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": workflow["id"]})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
            call(base, "/api/variables/copy", method="DELETE", status=204)
            # Explicit safe replacement is allowed; no masked placeholder is stored.
            changed = call(base, "/api/variables/old", method="PUT",
                           payload={"key": "REPLACEMENT", "value": "clean", "description": ""})
            assert not changed["redacted"] and changed["value"] == "clean", changed
    print("phase 223 legacy variable response/admission and graph/chat smoke passed")


if __name__ == "__main__":
    main()
