"""Reject credential-shaped expression literals before a new revision is written."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step, transform

KEY = "sk-" + "f6G2" * 6


def workflow(name, template):
    return chain(name, [transform("answer", operation="template", output_field="reply",
                                 template=template)])


def bad_workflow(name, template):
    # A set field is otherwise valid, so this exercises the revision-wide fence.
    return chain(name, [{"id": "answer", "kind": "set", "fields": {"reply": template}}])


def send(base, document, expected_revision=None, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": document, "expected_revision": expected_revision})


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p130.sqlite"
        with launch(test_binary(), database) as base:
            bad = bad_workflow("p130-refused", "{{input.absent | default: '" + KEY + "'}}")
            refused = send(base, bad, status=400)
            assert KEY[3:] not in json.dumps(refused), "credential echoed in refusal"
            assert "credential-shaped literal" in json.dumps(refused), refused
            with sqlite3.connect(database) as connection:
                assert connection.execute("SELECT count(*) FROM revisions WHERE workflow_id='p130-refused'").fetchone() == (0,)

            good = workflow("p130-clean", "{{input.absent | default: 'task-1'}}")
            send(base, good)
            later = bad_workflow("p130-clean", "{{input.absent | default: '" + KEY + "' | slice: 3}}")
            refused = send(base, later, expected_revision=1, status=400)
            assert KEY[3:] not in json.dumps(refused)
            assert "credential-shaped literal" in json.dumps(refused), refused
            with sqlite3.connect(database) as connection:
                rows = connection.execute("SELECT revision, document FROM revisions WHERE workflow_id='p130-clean'").fetchall()
                assert [row[0] for row in rows] == [1], rows
                assert KEY[3:] not in rows[0][1]
            run = run_to_end(base, "p130-clean", {})
            assert step(run, "answer")["output"]["reply"] == "task-1", run

            session = call(base, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "workflow", "workflow_id": "p130-clean", "title": "Safe revision"})
            turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            executed = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(executed, "answer")["output"]["reply"] == "task-1", executed
    print(json.dumps({"studio_phase130_expression_revision_fence": "passed"}))


if __name__ == "__main__":
    main()
