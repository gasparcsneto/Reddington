"""Scalar fallback and integer sizing inputs are strict, bounded, and run-local."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase105_numeric_expression_references_smoke import preview

DATA = {"empty": "", "fallback": "{{input.marker}}", "marker": "not-expanded",
        "text": "ação", "start": -3, "count": 2, "amount": 12.375}
CASES = [
    ("defaulted", "input.empty | default: input.fallback", "{{input.marker}}"),
    ("cap", "input.text | truncate: input.count", "aç"),
    ("part", "input.text | slice: input.start, input.count", "çã"),
    ("rounded", "input.amount | round: input.count", "12.38"),
]


def check_run(run):
    assert run["state"] == "succeeded", run
    for node, _, expected in CASES:
        assert step(run, node)["output"][node] == expected, run


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p185.sqlite") as base:
        for _, token, expected in CASES:
            result = preview(base, token, DATA)
            assert result["resolved_tokens"] == [token] and result["rendered"] == expected, result
        for value in ("2", 2.0, False, None, -1, 11):
            token = CASES[-1][1]
            result = preview(base, token, {**DATA, "count": value})
            assert result["unresolved_tokens"] == [token], result
        for token, data in [
            ("input.empty | default: input.absent", DATA),
            ("input.empty | default: input.fallback", {**DATA, "fallback": ["wrong"]}),
            ("input.empty | default: input.fallback", {**DATA, "fallback": "x" * (16 * 1024 + 1)}),
            ("input.empty | default: input.auth.password", {**DATA, "auth": {"password": "ordinary"}}),
            ("input.text | slice: vars.START, input.count", DATA),
        ]:
            assert preview(base, token, data)["unresolved_tokens"] == [token]
        for workflow_id, prefix in [
            ("p185-graph", []),
            ("p185-chat", [{"id": "data", "kind": "set", "fields": DATA}]),
        ]:
            save(base, chain(workflow_id, prefix + [
                transform(node, operation="template", output_field=node,
                          template="{{" + token + "}}") for node, token, _ in CASES
            ]))
        check_run(run_to_end(base, "p185-graph", DATA))
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p185-chat",
                                "title": "Scalar and integer arguments"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("phase 185 scalar and integer field operands smoke passed")


if __name__ == "__main__":
    main()
