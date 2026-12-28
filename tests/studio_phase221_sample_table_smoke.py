"""Read-only record tables use the same bounded, masked sample."""
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

DATA = {
    "customer": "Alice",
    "records": [
        {"id": 1, "name": "Ana", "optional": None, "password": "bluebird", "safe": "<b>literal</b>"},
        {"id": 2, "name": "Bo", "password": "violet"},
    ],
    "wide": [{f"c{i:02d}": i for i in range(13)}],
    "mixed": [1, {"k": 2}],
    "numbers": [1, 2],
}


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p221.sqlite") as base:
        workflow = chain("p221-table", [
            {"id": "produce", "kind": "set", "fields": DATA},
            transform("compose", operation="template", output_field="reply",
                      template="Hello {{$node.produce.customer}}"),
        ])
        workflow["name"] = "Sample records table"
        for index, node in enumerate(workflow["nodes"]):
            node["position"] = {"x": 80 + 280 * index, "y": 160}
        save(base, workflow)
        run = run_to_end(base, workflow["id"], {"trigger_marker": True})
        assert step(run, "compose")["output"]["reply"] == "Hello Alice", run
        result = call(base, "/api/workflows/p221-table/nodes/compose/upstream-sample?source_node=produce")
        assert result["redacted"] and not result["truncated"], result
        records = result["sample"]["records"]
        assert records[0]["optional"] is None and "optional" not in records[1], records
        assert [row["password"] for row in records] == ["***", "***"], records
        subprocess.run(
            ["node", str(Path(__file__).resolve().parent / "e2e/phase221_sample_table.cjs")],
            check=True, timeout=90, env={**os.environ, "REDDINGTON_SAMPLE_TABLE_BASE": base},
        )
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": workflow["id"]})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert step(linked, "compose")["output"]["reply"] == "Hello Alice", linked
    print("phase 221 sample table API/browser/graph/chat smoke passed")


if __name__ == "__main__":
    main()
