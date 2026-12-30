"""Exercise mapped scalar, date, list and boolean arguments through Studio."""

import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform
from studio_phase163_conditional_field_operands_smoke import preview
from studio_phase175_wait_resume_smoke import ended, resume, sleeping, start
from studio_phase207_item_settings_smoke import item_graph
from studio_phase224_expression_operands_smoke import template


DATA = {
    "empty": "", "fallback": "{{input.note}}", "note": "do not expand this",
    "text": "árvore", "count": 3, "number": 2.125, "places": 2,
    "time": "2026-03-09T14:05:00Z", "amount": 1, "unit": "day",
    "zone": "-03:00", "pattern": "yyyy-MM-dd HH:mm ZZ",
    "rows": [{"sku.id": 4, "password": "hidden"}, {"sku": {"id": 8}}],
    "field": "sku.id", "first": True, "second": False,
}

EXPRESSIONS = {
    "fallback": ("input.empty | default: input.fallback", "{{input.note}}"),
    "truncated": ("input.text | truncate: input.count", "árv"),
    "rounded": ("input.number | round: input.places", "2.13"),
    "date": ("input.time | date_add: input.amount, input.unit, input.zone | date: input.pattern",
             "2026-03-10 11:05 -03:00"),
    "selected": ("input.rows | pluck: input.field", "[4,null]"),
    "logic": ("input.first | bool_or: input.second | bool_not", "false"),
}


def preview_contract(base):
    for token, expected in EXPRESSIONS.values():
        result = preview(base, token, DATA)
        assert result["rendered"] == expected and result["resolved_tokens"] == [token], result

    for token, data in (
        (EXPRESSIONS["truncated"][0], {**DATA, "count": "3"}),
        (EXPRESSIONS["date"][0], {**DATA, "amount": 1.5}),
        (EXPRESSIONS["selected"][0], {**DATA, "field": "password"}),
        (EXPRESSIONS["selected"][0], {**DATA, "rows": [{"sku.id": 4}] * 1001}),
        (EXPRESSIONS["logic"][0], {**DATA, "second": "false"}),
        ("input.first | bool_and: input.auth.password", {**DATA, "auth": {"password": True}}),
    ):
        result = preview(base, token, data)
        assert result["unresolved_tokens"] == [token], result
        assert "hidden" not in json.dumps(result), result


def workflow_contract(base):
    nodes = [transform(f"map-{field}", operation="template", output_field=f"mapped_{field}",
                       template=template(token)) for field, (token, _) in EXPRESSIONS.items()]
    canvas = "mapped-operands-workflow"
    chat = "mapped-operands-chat"
    save(base, chain(canvas, nodes))
    save(base, chain(chat, [{"id": "seed", "kind": "set", "fields": DATA}, *nodes]))
    run = run_to_end(base, canvas, DATA)
    session = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": chat, "title": "Mapped operands",
    })
    turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                payload={"content": "Evaluate the mapped fields."})
    chat_run = call(base, f"/api/runs/{turn['assistant']['run_id']}")
    for candidate in (run, chat_run):
        assert candidate["state"] == "succeeded", candidate
        for field, (_, expected) in EXPRESSIONS.items():
            assert step(candidate, f"map-{field}")["output"][f"mapped_{field}"] == expected


def browser_contract(base):
    graph = chain("mapped-operands-editor", [
        transform("compose", operation="template", output_field="reply", template="Initial"),
    ])
    for index, node in enumerate(graph["nodes"]):
        node["position"] = {"x": 100 + 320 * index, "y": 180}
    save(base, graph)
    assert run_to_end(base, graph["id"], DATA)["state"] == "succeeded"
    token, expected = EXPRESSIONS["logic"]
    script = Path(__file__).parent / "e2e" / "phase224_expression_operands.cjs"
    subprocess.run(["node", str(script)], check=True, timeout=100, env={
        **os.environ, "REDDINGTON_PHASE224_BASE": base, "REDDINGTON_PHASE224_TEXT": template(token),
        "REDDINGTON_EXPRESSION_HELP": "bool_or", "REDDINGTON_EXPRESSION_RESULT": expected,
        "REDDINGTON_EXPRESSION_HELP_TEXT": "JSON boolean",
    })
    result = run_to_end(base, graph["id"], DATA)
    assert step(result, "compose")["output"]["reply"] == expected, result


def resumed_item_contract(base):
    workflow = item_graph("mapped-operands-resumed-items", [
        {"id": "pause", "kind": "wait", "wait_for_signal": True},
        transform("compute", operation="template", output_field="scaled", template=template(
            "input.value | times: input.resumed.body.scale | round: input.precision")),
    ])
    save(base, workflow)
    run = start(base, workflow["id"], {"items": [{"value": 1.25, "precision": 1},
                                                {"value": 2.8, "precision": 0}]})
    sleeping(base, run)
    assert resume(base, run, payload={"scale": 2})[0] == 200
    result = ended(base, run)
    assert result["state"] == "succeeded", result
    items = step(result, "compute")["output"]["items"]
    assert [item["json"]["scaled"] for item in items] == ["2.5", "6"], result
    assert [item["paired"] for item in items] == [
        [{"node": "pause", "port": "main", "index": index}] for index in range(2)
    ], result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "mapped.sqlite") as base:
        if args.browser:
            browser_contract(base)
        preview_contract(base)
        workflow_contract(base)
        resumed_item_contract(base)
    print(json.dumps({"studio_phase228_mapped_operands": "passed", "browser": args.browser}))


if __name__ == "__main__":
    main()
