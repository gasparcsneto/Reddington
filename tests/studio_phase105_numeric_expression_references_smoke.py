"""Numeric second operands from input fields in preview, workflows and linked chat."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

# As in the existing expression smoke, form the test credential-shaped value at runtime.
KEY = "sk-" + "f6G2" * 6


def preview(base, token, payload):
    return call(base, "/api/expressions/preview", method="POST",
                payload={"template": "{{" + token + "}}", "context": {"input": payload}})


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p105.sqlite") as base:
        payload = {"a": 7, "b": 2, "rows": [{"quantity": 4}], "text": "2", "label": "input.b",
                   "items": [{"price": 3}, {"price": 5}], "multiplier": 4}
        cases = {
            "input.a | plus: input.b": "9",
            "input.a | minus: input.b": "5",
            "input.a | times: input.rows.0.quantity | plus: 2": "30",
            "input.a | divided_by: input.b": "3.5",
            "input.a | modulo: input.b": "1",
            'input.label | replace: "input.b", "literal"': "literal",
        }
        for token, expected in cases.items():
            output = preview(base, token, payload)
            assert output["rendered"] == expected and output["resolved_tokens"] == [token], (token, output)
        for token in ("input.a | plus: input.absent", "input.a | plus: input.text",
                      "input.a | divided_by: input.zero", "input.a | plus: input.secret",
                      "input.a | plus: vars.B", "input.a | plus: input.b + 1",
                      'input.label | replace: input.b, "x"'):
            output = preview(base, token, {**payload, "zero": 0, "secret": KEY})
            assert output["unresolved_tokens"] == [token], (token, output)
            assert KEY[3:] not in json.dumps(output), token
            assert "{{" + token + "}}" in output["rendered"] or output["rendered"] == "***", output

        graph = chain("p105-expressions", [
            transform("calculate", operation="template", output_field="reply",
                      template="{{input.a | plus: input.b}}"),
            {"id": "each", "kind": "loop", "loop": {
                "items_path": "items", "item_var": "item", "mode": "sequential", "max_iterations": 10,
                "action_kind": "template", "continue_on_error": False,
                "template": '{{item.price | times: input.multiplier}}'}},
        ])
        save(base, graph)
        for b in (2, 4):
            run = run_to_end(base, "p105-expressions", {**payload, "b": b})
            assert run["state"] == "succeeded", run
            assert step(run, "calculate")["output"]["reply"] == str(7 + b), run
            assert [item["output"] for item in step(run, "each")["output"]["results"]] == [12, 20], run

        chat_graph = chain("p105-chat", [
            {"id": "numbers", "kind": "set", "fields": {"a": 3, "b": 4}},
            transform("answer", operation="template", output_field="reply",
                      template="{{input.a | times: input.b}}"),
        ])
        save(base, chat_graph)
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p105-chat", "title": "Numeric expression"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Calculate"})
        assert turn["assistant"]["run_id"] and "12" in turn["assistant"]["content"], turn
        executed = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert step(executed, "answer")["output"]["reply"] == "12", executed
    print("phase 105 numeric input expression references smoke passed")


if __name__ == "__main__":
    main()
