"""Exercise the bounded JMESPath helper in preview, Canvas, and workflow Chat."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform


RECORDS = [{"name": "cedar", "enabled": True}, {"name": "ash", "enabled": False},
           {"name": "birch", "enabled": True}]


def token(query):
    if '"' in query:
        # Use the other template quote so the query reaches the AST parser
        # with its own identifier quoting and escapes intact.
        assert "'" not in query
        return "input.records | jmespath: '" + query + "'"
    return "input.records | jmespath: " + json.dumps(query)


def template(inner):
    return "{{" + inner + "}}"


QUERY = token("[?enabled == `true`].name")
FILTER = template(QUERY)
FALLBACK = template(token("length(@)"))


def preview(base, inner, records):
    return call(base, "/api/expressions/preview", method="POST", payload={
        "template": template(inner), "context": {"input": {"records": records}},
    })


def check(base):
    functions = call(base, "/api/expressions/functions")["functions"]
    entry, = [item for item in functions if item["name"] == "jmespath"]
    assert entry["group"] == "List" and entry["usage"] == 'jmespath: "[*].name"', entry

    projected = '["cedar","birch"]'
    for inner, expected in (
        (QUERY, projected),
        (token("[*].name"), '["cedar","ash","birch"]'),
        (token("[1].name"), "ash"),
        (token('[0].{"label": name}'), '{"label":"cedar"}'),
        (token('[0].{"display name": name}'), '{"display name":"cedar"}'),
        (token("[?enabled == `true`].name") + ' | join: " / "', "cedar / birch"),
        (token("[8].name"), ""),
    ):
        item = preview(base, inner, RECORDS)
        assert item["rendered"] == expected, (inner, item)
        assert item["resolved_tokens"] == [inner] and not item["unresolved_tokens"], (inner, item)

    for inner, records in (
        (token("length(@)"), RECORDS),
        (token("[?"), RECORDS),
        (token("[?id == `9007199254740993`].name"), RECORDS),
        (token("[0].password"), RECORDS),
        (token('[0].{"pa\\u0073sword": name}'), RECORDS),
        (token("[*].name"), [*RECORDS, {"password": "opaque local example"}]),
        (token("[*].name"), [{"name": "sample"}] * 65),
        (token("[0].name" + " " * 260), RECORDS),
        ("input.records | jmespath: input.query", RECORDS),
        ('input.records | reverse | jmespath: "[*].name"', RECORDS),
        ('input.records.0.password | jmespath: "@"', [{"password": "opaque local example"}]),
    ):
        item = preview(base, inner, records)
        assert item["rendered"] == template(inner), (inner, item)
        assert not item["resolved_tokens"] and item["unresolved_tokens"] == [inner], (inner, item)
        assert "opaque local example" not in json.dumps(item)

    workflow = "p256-jmespath"
    save(base, chain(workflow, [
        {"id": "records", "kind": "set", "fields": {"records": RECORDS}},
        transform("project", operation="template", output_field="answer", template=FILTER),
        transform("unsupported", operation="template", output_field="unresolved", template=FALLBACK),
    ]))
    canvas = run_to_end(base, workflow, {})
    session = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": workflow, "title": "Filter records",
    })
    turn = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                payload={"content": "Read the selected records."})
    chat = call(base, f"/api/runs/{turn['assistant']['run_id']}")
    for run in (canvas, chat):
        assert run["state"] == "succeeded", run
        assert step(run, "project")["output"]["answer"] == projected, run
        assert step(run, "unsupported")["output"]["unresolved"] == FALLBACK, run


def main():
    with TemporaryDirectory() as folder, launch(test_binary(), Path(folder) / "jmespath.sqlite") as base:
        check(base)
    print(json.dumps({"studio_phase256_jmespath": "passed"}))


if __name__ == "__main__":
    main()
