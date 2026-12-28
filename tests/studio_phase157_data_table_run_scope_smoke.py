"""Data-table records and filters must use only the executing run."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step


def verify(run, prompt, count):
    assert run["state"] == "succeeded", run
    inserted = step(run, "insert")["output"]
    row = json.dumps(inserted["row"])
    assert "{{later.marker}}" in row and prompt in row, row
    assert "previous-run-only" not in row, row
    queried = step(run, "query")["output"]
    assert queried["count"] == count, queried
    assert all("{{later.marker}}" in json.dumps(item) for item in queried["rows"])


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "phase157.sqlite") as base:
        graph = chain("p157-table", [
            {"id": "insert", "kind": "data_table", "data_table": {
                "table_name": "scope_table", "operation": "insert",
                "record_template": {"actual": "{{start.prompt}}", "seen": "{{later.marker}}"},
            }},
            {"id": "query", "kind": "data_table", "data_table": {
                "table_name": "scope_table", "operation": "query",
                "filter_field": "seen", "filter_value": "{{later.marker}}",
            }},
            {"id": "later", "kind": "set", "fields": {"marker": "previous-run-only"}},
        ], schema=26)
        save(base, graph)
        verify(run_to_end(base, "p157-table", {"prompt": "first"}), "first", 1)
        verify(run_to_end(base, "p157-table", {"prompt": "second"}), "second", 2)
        thread = call(base, "/api/chat/sessions", method="POST", status=201,
                      payload={"mode": "workflow", "workflow_id": "p157-table"})
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "third"})
        verify(call(base, f"/api/runs/{turn['assistant']['run_id']}"), "third", 3)
    print(json.dumps({"studio_phase157_data_table_run_scope": "passed"}))


if __name__ == "__main__":
    main()
