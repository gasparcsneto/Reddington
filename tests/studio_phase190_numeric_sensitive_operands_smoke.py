"""Numeric operand references use the same sensitive-name fence as other operands."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase105_numeric_expression_references_smoke import preview

DATA = {"a": 7, "b": 2, "auth": {"password": 1357}, "API_KEY": 2468,
        "rows": [{"token_count": 5, "quantity": 2}]}
BLOCKED = ["input.a | plus: input.auth.password",
           "input.a | times: input.API_KEY",
           "input.a | modulo: input.rows.0.token_count"]
SAFE = "input.a | plus: input.rows.0.quantity"


def check_run(run):
    assert run["state"] == "succeeded", run
    assert step(run, "safe")["output"]["safe"] == "9", run
    for i, token in enumerate(BLOCKED):
        node = f"refused-{i}"
        assert step(run, node)["output"][node] == "{{" + token + "}}", run


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p190.sqlite") as base:
        for name in ("plus", "minus", "times", "divided_by", "modulo"):
            for path in ("auth.password", "API_KEY", "rows.0.token_count"):
                token = f"input.a | {name}: input.{path}"
                result = preview(base, token, DATA)
                assert result["unresolved_tokens"] == [token], result
                assert result["rendered"] == "{{" + token + "}}", result
        result = preview(base, SAFE, DATA)
        assert result["resolved_tokens"] == [SAFE] and result["rendered"] == "9", result
        for workflow_id, prefix in [
            ("p190-graph", []),
            ("p190-chat", [{"id": "data", "kind": "set", "fields": DATA}]),
        ]:
            nodes = [transform("safe", operation="template", output_field="safe",
                               template="{{" + SAFE + "}}")]
            for i, token in enumerate(BLOCKED):
                node = f"refused-{i}"
                nodes.append(transform(node, operation="template", output_field=node,
                                       template="{{" + token + "}}"))
            save(base, chain(workflow_id, prefix + nodes))
        check_run(run_to_end(base, "p190-graph", DATA))
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p190-chat",
                                "title": "Numeric reference fence"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("phase 190 numeric sensitive operands smoke passed")


if __name__ == "__main__":
    main()
