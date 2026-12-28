"""Exact boolean expression composition in preview, graph and linked chat."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase105_numeric_expression_references_smoke import preview

DATA = {"decision": "yes", "approved": True, "blocked": False, "text": "true"}
CASES = [
    ("and", "input.decision | if_equal: 'yes', true, false | bool_and: input.approved",
     "true"),
    ("or", "input.blocked | bool_or: input.approved", "true"),
    ("not", "input.approved | bool_not", "false"),
    ("decision", "input.decision | if_equal: 'yes', true, false | bool_and: input.approved"
                 " | bool_not | if_equal: false, 'go', 'stop'", "go"),
]


def check_run(run):
    assert run["state"] == "succeeded", run
    for node, _, expected in CASES:
        assert step(run, node)["output"][node] == expected, run


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p191.sqlite") as base:
        catalog = call(base, "/api/expressions/functions")["functions"]
        assert {item["name"] for item in catalog if item["group"] == "Logic"} == {
            "bool_and", "bool_or", "bool_not"}
        for _, token, expected in CASES:
            result = preview(base, token, DATA)
            assert result["resolved_tokens"] == [token] and result["rendered"] == expected, result
        for token, data in [
            ("input.blocked | bool_and: input.approved", {**DATA, "approved": "true"}),
            ("input.approved | bool_or: input.absent", DATA),
            ("input.approved | bool_or: input.auth.password", {**DATA, "auth": {"password": True}}),
            ("input.text | bool_not", DATA),
            ("input.approved | bool_and: 1", DATA),
            ("input.approved | bool_not: false", DATA),
        ]:
            result = preview(base, token, data)
            assert result["unresolved_tokens"] == [token], result
        for workflow_id, prefix in [
            ("p191-graph", []),
            ("p191-chat", [{"id": "data", "kind": "set", "fields": DATA}]),
        ]:
            save(base, chain(workflow_id, prefix + [
                transform(node, operation="template", output_field=node,
                          template="{{" + token + "}}") for node, token, _ in CASES
            ]))
        check_run(run_to_end(base, "p191-graph", DATA))
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p191-chat",
                                "title": "Boolean expressions"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("phase 191 boolean expression smoke passed")


if __name__ == "__main__":
    main()
