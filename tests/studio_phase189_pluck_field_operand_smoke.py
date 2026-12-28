"""Dynamic pluck uses one safe exact field name with shared rendering."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase105_numeric_expression_references_smoke import preview

DATA = {"items": [{"sku": "a", "x.y": 4, "password": "ordinary"},
                  {"sku": "b", "x": {"y": 8}}, {"sku": "{{input.marker}}"}],
        "field": "sku", "dotted": "x.y", "marker": "not-expanded"}
CASES = [
    ("selected", 'input.items | pluck: input.field | join: "/"', "a/b/{{input.marker}}"),
    ("exact", 'input.items | pluck: input.dotted | join: "/"', "4//"),
]


def check_run(run):
    assert run["state"] == "succeeded", run
    for node, _, expected in CASES:
        assert step(run, node)["output"][node] == expected, run


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p189.sqlite") as base:
        for _, token, expected in CASES:
            result = preview(base, token, DATA)
            assert result["resolved_tokens"] == [token] and result["rendered"] == expected, result
        token = CASES[0][1]
        for invalid in (None, 1, ["sku"], "", "x" * 257, "sku\n", "password", "API_KEY"):
            result = preview(base, token, {**DATA, "field": invalid})
            assert result["unresolved_tokens"] == [token], result
        for token in ("input.items | pluck: input.absent",
                      "input.items | pluck: input.auth.password",
                      "input.items | pluck: vars.FIELD",
                      "input.items | pluck: input.field()"):
            result = preview(base, token, {**DATA, "auth": {"password": "sku"}})
            assert result["unresolved_tokens"] == [token], result
        for workflow_id, prefix in [
            ("p189-graph", []),
            ("p189-chat", [{"id": "data", "kind": "set", "fields": DATA}]),
        ]:
            save(base, chain(workflow_id, prefix + [
                transform(node, operation="template", output_field=node,
                          template="{{" + token + "}}") for node, token, _ in CASES
            ]))
        check_run(run_to_end(base, "p189-graph", DATA))
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p189-chat",
                                "title": "Exact pluck field"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        check_run(call(base, f"/api/runs/{turn['assistant']['run_id']}"))
    print("phase 189 dynamic pluck field smoke passed")


if __name__ == "__main__":
    main()
