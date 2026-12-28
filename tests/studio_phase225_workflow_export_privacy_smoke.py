"""Known sensitive workspace literals cannot be exported via graph bundle or CLI."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step, transform
from studio_phase154_http_form_body_smoke import save
from studio_phase161_cli_export_import_smoke import cli

LEGACY = "buried-value"


def flow(flow_id, template):
    return chain(flow_id, [
        transform("compose", operation="template", output_field="reply", template=template),
    ])


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p225.sqlite"
        with launch(test_binary(), database) as base:
            call(base, "/api/workspaces", method="POST", status=201,
                 payload={"id": "p225-other", "name": "Other"})
            save(base, flow("p225-historic", LEGACY))
            save(base, flow("p225-other-flow", LEGACY), workspace="p225-other")
            with sqlite3.connect(database) as conn:
                conn.execute("INSERT INTO workspace_variables VALUES (?,'default',?,?,?,1,1)",
                             ("legacy", "LEGACY_SECRET", LEGACY, "old record"))
            error = call(base, "/api/workflows/p225-historic/export", status=400)
            assert LEGACY not in json.dumps(error), error
            refused = cli(database, "export", "p225-historic", code=64)
            assert refused.stdout == "" and LEGACY not in refused.stderr, refused.stderr

            # The same text in another workspace must not be treated as known there.
            assert LEGACY in json.dumps(call(base, "/api/workflows/p225-other-flow/export"))
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"workflow": flow("p225-historic", "ordinary"), "expected_revision": 1})
            exported = call(base, "/api/workflows/p225-historic/export")
            assert exported["revision"] == 2 and LEGACY not in json.dumps(exported), exported
            assert json.loads(cli(database, "export", "p225-historic").stdout) == exported
            old = call(base, "/api/workflows/p225-historic/export?revision=1", status=400)
            assert LEGACY not in json.dumps(old), old
            refused = cli(database, "export", "p225-historic", "--revision", "1", code=64)
            assert refused.stdout == "" and LEGACY not in refused.stderr, refused.stderr
            result = run_to_end(base, "p225-historic", {})
            assert step(result, "compose")["output"]["reply"] == "ordinary", result
            thread = call(base, "/api/chat/sessions", method="POST", status=201,
                          payload={"mode": "workflow", "workflow_id": "p225-historic"})
            turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "compose")["output"]["reply"] == "ordinary", linked
    print("phase 225 workflow export privacy, CLI, graph/chat smoke passed")


if __name__ == "__main__":
    main()
