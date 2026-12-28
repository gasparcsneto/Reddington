"""Strict scalar conditional expressions in preview, graph and workflow chat."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

KEY = "sk-" + "f6G2" * 6


def preview(base, token, payload):
    return call(base, "/api/expressions/preview", method="POST",
                payload={"template": "{{" + token + "}}", "context": {"input": payload}})


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p128.sqlite") as base:
        payload = {"decision": "yes", "number": 1, "text": "1", "flag": False,
                   "items": [1]}
        cases = {
            "input.decision | if_equal: 'yes', 'accepted', 'other'": "accepted",
            "input.text | if_equal: 1, 'equal', 'different'": "different",
            "input.number | if_equal: input.text, 'yes', 'no'": "no",
            "input.number | if_equal: 1, 5, 0 | plus: 3": "8",
            "input.flag | if_equal: false, 'no', 'yes'": "no",
            "input.absent | if_equal: null, 'missing', 'present'": "missing",
        }
        for token, expected in cases.items():
            page = preview(base, token, payload)
            assert page["rendered"] == expected and page["resolved_tokens"] == [token], (token, page)
        for token in ("input.items | if_equal: 1, 'yes', 'no'",
                      "input.number | if_equal: 1, 'yes'",
                      "input.number | if_equal: input.absent, 'yes', 'no'",
                      "input.secret | if_equal: 'something', 'yes', 'no'"):
            page = preview(base, token, {**payload, "secret": KEY})
            assert page["unresolved_tokens"] == [token], (token, page)
            assert KEY[3:] not in json.dumps(page), token
        catalog = call(base, "/api/expressions/functions")["functions"]
        assert len([item for item in catalog if item["name"] == "if_equal"]) == 1

        graph = chain("p128-conditional", [
            transform("decision", operation="template", output_field="reply",
                      template="{{input.decision | if_equal: 'yes', 'accepted', 'other'}}"),
        ])
        save(base, graph)
        for value, expected in [("yes", "accepted"), ("no", "other")]:
            run = run_to_end(base, "p128-conditional", {"decision": value})
            assert run["state"] == "succeeded", run
            assert step(run, "decision")["output"]["reply"] == expected, run

        chat_graph = chain("p128-chat", [
            {"id": "data", "kind": "set", "fields": {"decision": "yes"}},
            transform("answer", operation="template", output_field="reply",
                      template="{{input.decision | if_equal: 'yes', 'accepted', 'other'}}"),
        ])
        save(base, chat_graph)
        session = call(base, "/api/chat/sessions", method="POST", status=201,
                       payload={"mode": "workflow", "workflow_id": "p128-chat", "title": "Conditional"})
        turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                    payload={"content": "Evaluate"})
        assert turn["assistant"]["run_id"] and "accepted" in turn["assistant"]["content"], turn
        executed = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert step(executed, "answer")["output"]["reply"] == "accepted", executed
    print(json.dumps({"studio_phase128_conditional_expressions": "passed"}))


if __name__ == "__main__":
    main()
