"""Qualify exact text operands and signed division in preview, Canvas and Chat."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase163_conditional_field_operands_smoke import KEY, preview

MINIMUM = -(2 ** 63)
TEXT = "input.text | replace: input.old, input.new"
SEPARATORS = "input.text | split: input.separator | join: input.glue"
DIVISION = "input.a | divided_by: input.b"
DATA = {"text": "red/red", "old": "red", "new": "{{input.marker}}", "separator": "/",
        "glue": " | ", "marker": "must-not-expand", "a": MINIMUM, "b": -1}


def template(token):
    return "{{" + token + "}}"


def check_preview(base):
    for token, data, expected in [
        (TEXT, DATA, "{{input.marker}}/{{input.marker}}"),
        (SEPARATORS, DATA, "red | red"),
        (DIVISION, {**DATA, "b": 1}, str(MINIMUM)),
        (DIVISION, {**DATA, "a": 7, "b": 2}, "3.5"),
    ]:
        view = preview(base, token, data)
        assert view["rendered"] == expected and view["resolved_tokens"] == [token], view

    for token, data in [
        (TEXT, {**DATA, "new": None}),
        (TEXT, {**DATA, "new": 2}),
        (TEXT, {**DATA, "new": ["red"]}),
        (TEXT, {**DATA, "new": KEY}),
        (TEXT, {**DATA, "new": "a" * (16 * 1024 + 1)}),
        (DIVISION, DATA),
        (DIVISION, {**DATA, "b": 0}),
        ("input.a | divided_by: -1", DATA),
        ("input.a | plus: input.auth.password", {**DATA, "auth": {"password": 2}}),
        ("input.text | split: input.auth.password", {**DATA, "auth": {"password": "ordinary"}}),
        ("input.text | join: vars.glue", DATA),
        ("input.text | split: input.separator()", DATA),
    ]:
        view = preview(base, token, data)
        assert view["unresolved_tokens"] == [token], view
        assert KEY[3:] not in json.dumps(view)
        assert "ordinary" not in json.dumps(view)


def check_workflows(base):
    for workflow_key, prefix in [
        ("expression-operands", []),
        ("expression-operands-chat", [{"id": "seed", "kind": "set", "fields": DATA}]),
    ]:
        save(base, chain(workflow_key, prefix + [
            transform("mapped", operation="template", output_field="mapped", template=template(TEXT)),
            transform("division", operation="template", output_field="division", template=template(DIVISION)),
            transform("join", operation="template", output_field="reply", template=template(SEPARATORS)),
        ]))
    graph = run_to_end(base, "expression-operands", DATA)
    session = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": "expression-operands-chat", "title": "Expression operands",
    })
    turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                payload={"content": "Evaluate the saved expressions."})
    chat = call(base, f"/api/runs/{turn['assistant']['run_id']}")
    for run in (graph, chat):
        assert run["state"] == "succeeded", run
        assert step(run, "mapped")["output"]["mapped"] == "{{input.marker}}/{{input.marker}}"
        assert step(run, "division")["output"]["division"] == template(DIVISION)
        assert step(run, "join")["output"]["reply"] == "red | red"


def check_browser(base):
    workflow = chain("expression-operands-editor", [
        transform("compose", operation="template", output_field="reply", template="Initial"),
    ])
    for index, node in enumerate(workflow["nodes"]):
        node["position"] = {"x": 100 + 320 * index, "y": 180}
    save(base, workflow)
    assert run_to_end(base, workflow["id"], DATA)["state"] == "succeeded"
    script = Path(__file__).parent / "e2e" / "phase224_expression_operands.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100,
                   env={**os.environ, "REDDINGTON_PHASE224_BASE": base, "REDDINGTON_PHASE224_TEXT": template(TEXT)})
    result = run_to_end(base, workflow["id"], DATA)
    assert step(result, "compose")["output"]["reply"] == "{{input.marker}}/{{input.marker}}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "expressions.sqlite") as base:
        if args.browser:
            check_browser(base)
        check_preview(base)
        check_workflows(base)
    print(json.dumps({"studio_phase224_expression_operands": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
