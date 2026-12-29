"""Strict date argument references in shared preview, graph and linked chat."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase105_numeric_expression_references_smoke import preview

DATA = {"stamp": "2026-03-09T14:05:00Z", "amount": 1, "unit": "day",
        "zone": "-03:00", "format": "yyyy-MM-dd HH:mm ZZ",
        "before": "2026-03-07T15:00:00Z", "dst_zone": "America/New_York"}
CASES = [
    ("local", "input.stamp | date_in: input.zone", "2026-03-09T11:05:00-03:00"),
    ("shifted", "input.stamp | date_add: input.amount, input.unit, input.zone | date: input.format",
     "2026-03-10 11:05 -03:00"),
    ("dst", "input.before | date_add: input.amount, input.unit, input.dst_zone",
     "2026-03-08T10:00:00-04:00"),
]


def check_run(run):
    assert run["state"] == "succeeded", run
    for node, _, expected in CASES:
        assert step(run, node)["output"][node] == expected, run


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p188.sqlite") as base:
        for _, token, expected in CASES:
            result = preview(base, token, DATA)
            assert result["resolved_tokens"] == [token] and result["rendered"] == expected, result
        for field, invalid in [
            ("amount", "1"), ("amount", 1.0), ("amount", False),
            ("unit", "fortnight"), ("unit", ["day"]), ("zone", "Nowhere/Missing"),
            ("zone", "x" * 65), ("format", ""), ("format", "x" * 65),
        ]:
            token = CASES[1][1]
            result = preview(base, token, {**DATA, field: invalid})
            assert result["unresolved_tokens"] == [token], result
        for token in [
            "input.stamp | date: input.absent",
            "input.stamp | date: input.auth.password",
            "input.stamp | date_in: vars.ZONE",
            "input.stamp | date_add: input.amount + 1, input.unit",
        ]:
            result = preview(base, token, {**DATA, "auth": {"password": "ordinary"}})
            assert result["unresolved_tokens"] == [token], result
        for workflow_id, prefix in [
            ("p188-graph", []),
            ("p188-chat", [{"id": "data", "kind": "set", "fields": DATA}]),
        ]:
            save(base, chain(workflow_id, prefix + [
                transform(node, operation="template", output_field=node,
                          template="{{" + token + "}}") for node, token, _ in CASES
            ]))
        check_run(run_to_end(base, "p188-graph", DATA))
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p188-chat",
                                "title": "Date field arguments"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("phase 188 date field operands smoke passed")


if __name__ == "__main__":
    main()
