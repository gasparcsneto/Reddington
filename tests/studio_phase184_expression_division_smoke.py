"""Signed integer division must not fall through to approximate floating point on overflow."""
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase105_numeric_expression_references_smoke import preview

MINIMUM = -(2 ** 63)
TOKEN = "input.a | divided_by: input.b"
TEMPLATE = "{{" + TOKEN + "}}"


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p184.sqlite") as base:
        for token, data, expected in [
            (TOKEN, {"a": MINIMUM, "b": -1}, None),
            ("input.a | divided_by: -1", {"a": MINIMUM}, None),
            (TOKEN, {"a": MINIMUM, "b": 0}, None),
            (TOKEN, {"a": MINIMUM, "b": 1}, str(MINIMUM)),
            (TOKEN, {"a": 7, "b": 2}, "3.5"),
        ]:
            result = preview(base, token, data)
            if expected is None:
                assert result["unresolved_tokens"] == [token], result
                assert result["rendered"] == "{{" + token + "}}", result
            else:
                assert result["resolved_tokens"] == [token], result
                assert result["rendered"] == expected, result

        for workflow_id, prefix in [
            ("p184-graph", []),
            ("p184-chat", [{"id": "numbers", "kind": "set",
                            "fields": {"a": MINIMUM, "b": -1}}]),
        ]:
            save(base, chain(workflow_id, prefix + [
                transform("answer", operation="template", output_field="reply",
                          template=TEMPLATE),
            ]))
        for data, expected in [
            ({"a": MINIMUM, "b": -1}, TEMPLATE),
            ({"a": MINIMUM, "b": 1}, str(MINIMUM)),
            ({"a": 7, "b": 2}, "3.5"),
        ]:
            run = run_to_end(base, "p184-graph", data)
            assert run["state"] == "succeeded", run
            assert step(run, "answer")["output"]["reply"] == expected, run
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p184-chat",
                                "title": "Signed integer division"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Calculate"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert linked["state"] == "succeeded", linked
        assert step(linked, "answer")["output"]["reply"] == TEMPLATE, linked
    print("phase 184 signed integer division smoke passed")


if __name__ == "__main__":
    main()
