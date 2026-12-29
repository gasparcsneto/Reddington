"""Export refuses legacy sensitive rows and known copies without mutating them."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

LEGACY = "buried-value"


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p224.sqlite"
        with launch(test_binary(), database) as base:
            call(base, "/api/variables", method="POST", status=201,
                 payload={"id": "safe", "key": "NAME", "value": "Alice"})
            for flow_id, template in (
                ("p224-safe", "Hello {{vars.NAME}}"),
                ("p224-dependency", "{{vars.LEGACY_SECRET}}"),
                ("p224-copy", "prefix " + LEGACY),
            ):
                save(base, chain(flow_id, [
                    transform("compose", operation="template", output_field="reply",
                              template=template),
                ]))

            def package(flow_id, include=True, status=200):
                result = call(base, "/api/packages/export", method="POST", status=status,
                              payload={"id": "privacy-kit", "name": "Privacy kit",
                                       "workflow_ids": [flow_id], "include_dependencies": include})
                assert LEGACY not in json.dumps(result), result
                return result

            assert package("p224-safe")["contents"]["variables"][0]["value"] == "Alice"
            assert call(base, "/api/workspaces/default/bundle")["variables"][0]["value"] == "Alice"
            with sqlite3.connect(database) as conn:
                conn.execute("INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
                             ("old", "LEGACY_SECRET", LEGACY, "old record"))
            failed = call(base, "/api/workspaces/default/bundle", status=400)
            assert LEGACY not in json.dumps(failed), failed
            assert package("p224-safe")["contents"]["variables"][0]["value"] == "Alice"
            assert not package("p224-dependency", include=False)["contents"]["variables"]
            package("p224-dependency", status=400)
            package("p224-copy", include=False, status=400)
            with sqlite3.connect(database) as conn:
                assert conn.execute("SELECT value FROM workspace_variables WHERE id='old'").fetchone()[0] == LEGACY

            run = run_to_end(base, "p224-safe", {})
            assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p224-safe"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 224 bundle/package variable privacy and graph/chat smoke passed")


if __name__ == "__main__":
    main()
