"""Refuse long credential-shaped provider keys before any revision is written."""
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

KEY = "sk-" + "f6G2" * 6


def graph(name, fields):
    return chain(name, [{"id": "data", "kind": "set", "fields": fields}], schema=26)


def save(base, doc, expected=None, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": doc, "expected_revision": expected})


def no_key(result):
    assert KEY[3:] not in json.dumps(result), "credential-shaped fixture reached a response"


def refused(base, doc, expected=None):
    result = save(base, doc, expected=expected, status=400)
    no_key(result)
    assert "credential-shaped provider keys" in json.dumps(result), "unexpected refusal"


def main():
    with TemporaryDirectory() as folder:
        database = Path(folder) / "p167.sqlite"
        with launch(test_binary(), database) as base:
            # Direct nested literal strings and keys are both otherwise valid
            # Set data. A direct LLM prompt used to have the same hole.
            refused(base, graph("p167-value", {"nested": [{"note": "literal " + KEY}]}))
            refused(base, graph("p167-key", {"nested": [{KEY: "value"}]}))
            model = chain("p167-prompt", [{
                "id": "ask", "kind": "llm",
                "model": {"provider_id": "llama-local", "prompt": "literal " + KEY,
                          "output_field": "reply"},
            }], schema=26)
            refused(base, model)
            for name in ("p167-value", "p167-key", "p167-prompt"):
                no_key(call(base, f"/api/workflows/{name}", status=404))

            # Short examples and ordinary documentation are not rejected by
            # this narrow literal fence. This graph is only saved, not run.
            save(base, graph("p167-docs", {
                "example": "sk-example", "note": "Authorization: Bearer $TOKEN",
                "plain": "task-1 risk-free",
            }))
            no_key(save(base, graph("p167-clean", {"reply": "task-1"})))
            refused(base, graph("p167-clean", {"reply": KEY}), expected=1)
            with sqlite3.connect(database) as db:
                rows = db.execute(
                    "SELECT workflow_id, revision, document FROM revisions WHERE workflow_id LIKE 'p167-%'"
                ).fetchall()
                assert sorted((row[0], row[1]) for row in rows) == [("p167-clean", 1), ("p167-docs", 1)]
                assert all(KEY[3:] not in row[2] for row in rows), "fixture stored in revision"

            run = run_to_end(base, "p167-clean", {})
            assert run["state"] == "succeeded"
            assert step(run, "data")["output"]["reply"] == "task-1"
            no_key(run)
            session = call(base, "/api/chat/sessions", method="POST", status=201,
                           payload={"mode": "workflow", "workflow_id": "p167-clean", "title": "Clean revision"})
            turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                        payload={"content": "Evaluate"})
            linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
            assert step(linked, "data")["output"]["reply"] == "task-1"
            no_key([turn, linked])
    print(json.dumps({"studio_phase167_provider_key_revision_fence": "passed"}))


if __name__ == "__main__":
    main()
