"""Text expression arguments can read bounded, non-sensitive string fields."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase163_conditional_field_operands_smoke import preview

DATA = {"text": "red/red", "from": "red", "to": "{{input.marker}}",
        "separator": "/", "glue": " | ", "marker": "must-not-expand"}
REPLACE = "input.text | replace: input.from, input.to"
SPLIT_JOIN = "input.text | split: input.separator | join: input.glue"
KEY = "sk-" + "f6G2" * 6


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "p183.sqlite") as base:
        for token, expected in [
            (REPLACE, "{{input.marker}}/{{input.marker}}"),
            (SPLIT_JOIN, "red | red"),
            ("input.text | replace: 'red', input.glue", " | / | "),
        ]:
            result = preview(base, token, DATA)
            assert result["rendered"] == expected and result["resolved_tokens"] == [token], result
        for patch in [{"to": 1}, {"to": None}, {"to": ["x"]}, {"to": KEY},
                      {"to": "x" * (16 * 1024 + 1)}]:
            refused = preview(base, REPLACE, {**DATA, **patch})
            assert refused["unresolved_tokens"] == [REPLACE], refused
            assert KEY[3:] not in json.dumps(refused)
        token = "input.text | replace: input.from, input.auth.password"
        refused = preview(base, token, {**DATA, "auth": {"password": "ordinary-looking"}})
        assert refused["unresolved_tokens"] == [token], refused
        assert "ordinary-looking" not in json.dumps(refused)
        for token in ["input.text | join: vars.SEP", "input.text | split: input.separator()",
                      "input.text | upper: input.glue"]:
            assert preview(base, token, DATA)["unresolved_tokens"] == [token]
        for workflow_id, prefix in [
            ("p183-graph", []),
            ("p183-chat", [{"id": "data", "kind": "set", "fields": DATA}]),
        ]:
            save(base, chain(workflow_id, prefix + [
                transform("replace", operation="template", output_field="replaced",
                          template="{{" + REPLACE + "}}"),
                transform("joined", operation="template", output_field="reply",
                          template="{{" + SPLIT_JOIN + "}}"),
            ]))
        graph = run_to_end(base, "p183-graph", DATA)
        assert graph["state"] == "succeeded", graph
        assert step(graph, "replace")["output"]["replaced"] == "{{input.marker}}/{{input.marker}}"
        assert step(graph, "joined")["output"]["reply"] == "red | red"
        thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
            "mode": "workflow", "workflow_id": "p183-chat", "title": "Text field references",
        })
        turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                    payload={"content": "Evaluate text"})
        linked = call(base, f"/api/runs/{turn['assistant']['run_id']}")
        assert linked["state"] == "succeeded", linked
        assert step(linked, "replace")["output"]["replaced"] == "{{input.marker}}/{{input.marker}}"
        assert step(linked, "joined")["output"]["reply"] == "red | red"
    print("phase 183 text field operands smoke passed")


if __name__ == "__main__":
    main()
