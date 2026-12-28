"""Scalar field operands are read once, typed strictly and checked in both branches."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

KEY = "sk-" + "f6G2" * 6
TOKEN = "input.actual | if_equal: input.expected, input.yes, input.no"
EXPR = "{{" + TOKEN + "}}"
DATA = {"actual": 1, "expected": 1, "yes": "{{input.marker}}", "no": "different",
        "marker": "must-not-expand"}


def preview(base, token, payload):
    return call(base, "/api/expressions/preview", method="POST",
                payload={"template": "{{" + token + "}}", "context": {"input": payload}})


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p163.sqlite") as base:
        for patch, expected in [({}, "{{input.marker}}"), ({"actual": "1"}, "different"),
                                ({"actual": False, "expected": False}, "{{input.marker}}"),
                                ({"actual": None, "expected": None}, "{{input.marker}}")]:
            value = preview(base, TOKEN, {**DATA, **patch})
            assert value["rendered"] == expected and value["resolved_tokens"] == [TOKEN], value
        for payload in [{**DATA, "no": KEY}, {**DATA, "no": {"nested": "not scalar"}},
                        {key: value for key, value in DATA.items() if key != "no"}]:
            result = preview(base, TOKEN, payload)
            assert result["unresolved_tokens"] == [TOKEN], result
            assert KEY[3:] not in json.dumps(result)
        named = "input.actual | if_equal: input.auth.password, 'yes', 'no'"
        blocked = preview(base, named, {**DATA, "auth": {"password": 1}})
        assert blocked["unresolved_tokens"] == [named], blocked
        quoted = preview(base, "input.actual | if_equal: 'input.expected', 'yes', 'no'",
                         {**DATA, "actual": "input.expected"})
        assert quoted["rendered"] == "yes", quoted
        for token in ["input.actual | if_equal: vars.EXPECTED, 'yes', 'no'",
                      "input.actual | if_equal: input.expected(), 'yes', 'no'"]:
            assert preview(base, token, DATA)["unresolved_tokens"] == [token]
        save(base, chain("p163-graph", [
            transform("answer", operation="template", output_field="reply", template=EXPR),
        ]))
        for actual, expected in [(1, "{{input.marker}}"), ("1", "different")]:
            run = run_to_end(base, "p163-graph", {**DATA, "actual": actual})
            assert run["state"] == "succeeded" and step(run, "answer")["output"]["reply"] == expected, run
        save(base, chain("p163-chat", [
            {"id": "data", "kind": "set", "fields": DATA},
            transform("answer", operation="template", output_field="reply", template=EXPR),
        ]))
        thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
            "mode": "workflow", "workflow_id": "p163-chat", "title": "Field comparison",
        })
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        view = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert view["state"] == "succeeded"
        assert step(view, "answer")["output"]["reply"] == "{{input.marker}}", view
    print(json.dumps({"studio_phase163_conditional_field_operands": "passed"}))


if __name__ == "__main__":
    main()
