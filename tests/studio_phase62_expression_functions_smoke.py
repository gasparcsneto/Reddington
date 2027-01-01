"""Functions in template tokens through the real server: the catalog, the
live preview, a workflow run (transform, loop, cache key), the preflight
check, and what the n8n converter now writes with them."""

import json
import sqlite3
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform

# Built at run time: no key-shaped literal lives in the repository.
KEY = "sk-" + "f6G2" * 6
ORDER = {
    "customer": {"name": "  ana souza ", "email": "", "tags": ["vip", "br"]},
    "items": [{"sku": "a-1", "price": 5}, {"sku": "b-2", "price": 20.5}],
    "created": "2026-03-09T14:05:00Z",
    "note": "a&b c",
}


def catalog(base):
    listed = call(base, "/api/expressions/functions")
    names = [item["name"] for item in listed["functions"]]
    assert len(names) == 39 and len(set(names)) == 39, names
    assert {item["group"] for item in listed["functions"]} == {"Text", "List", "Number", "Date", "Logic"}
    for expected in ["upper", "default", "length", "join", "pluck", "sum", "round", "date", "date_add", "url_encode",
                     "bool_and", "bool_or", "bool_not"]:
        assert expected in names, expected
    assert all(item["usage"].startswith(item["name"]) and item["about"] for item in listed["functions"])
    assert listed["clock"] == ["$now", "$today"] and listed["max_per_token"] == 8, listed
    return listed


def preview(base, template, **context):
    return call(base, "/api/expressions/preview", method="POST",
                payload={"template": template, "context": {"input": ORDER, **context}})


def previews(base, listed):
    cases = {
        "{{input.customer.name | trim | capitalize}}": "Ana souza",
        "{{input.customer.email | default: \"no email\"}}": "no email",
        "{{input.customer.phone | default: \"no phone\"}}": "no phone",
        "{{input.customer.tags | join: \" / \" | upper}}": "VIP / BR",
        "{{input.items | length}}": "2",
        "{{input.items.1.sku}}": "b-2",
        "{{input.items | pluck: \"price\" | sum | times: 1.1 | round: 2}}": "28.05",
        "{{input.items | pluck: \"sku\" | first | replace: \"-\", \"_\"}}": "a_1",
        "{{input.created | date: \"dd/MM/yyyy HH:mm\"}}": "09/03/2026 14:05",
        "{{input.created | date_add: 30, \"day\" | date: \"yyyy-MM-dd\"}}": "2026-04-08",
        "q={{input.note | url_encode}}": "q=a%26b%20c",
        "{{vars.REGION | upper}}-{{input.items | length | plus: 1}}": "EU-3",
    }
    for template, expected in cases.items():
        done = preview(base, template, vars={"REGION": "eu"})
        assert done["rendered"] == expected and not done["unresolved_tokens"], (template, done)
    # Every function of the catalog is one the renderer knows.
    samples = {"Text": "input.note", "List": "input.items", "Number": "input.items.0.price",
               "Date": "input.created", "Logic": "input.active"}
    special = {"join": "input.customer.tags", "sum": "input.prices", "min": "input.prices", "max": "input.prices",
               "keys": "input.customer", "number": "input.text_number", "length": "input.items", "first": "input.items",
               "last": "input.items", "reverse": "input.items", "pluck": "input.items", "json": "input.customer",
               "jmespath": "input.names"}
    for item in listed["functions"]:
        head = special.get(item["name"], samples[item["group"]])
        token = f"{head} | {item['usage']}"
        done = preview(base, "{{" + token + "}}",
                       input={**ORDER, "prices": [3, 1.5], "text_number": "12.5", "active": True,
                              "names": [{"name": "Ana"}]})
        assert done["resolved_tokens"] == [token] and not done["unresolved_tokens"], (token, done)

    # What cannot be worked out stays in the text and is named.
    for token in ["input.customer.name | shout", "input.items | upper", "input.items | length | divided_by: 0",
                  "input.customer.name | upper: 1", "input.secret | slice: 3"]:
        done = preview(base, "x {{" + token + "}} y", input={**ORDER, "secret": KEY})
        assert done["unresolved_tokens"] == [token], (token, done)
        assert "{{" + token + "}}" in done["rendered"] or done["rendered"] == "***", (token, done)
        assert KEY[3:] not in json.dumps(done), token

    now = preview(base, "{{$now}}|{{$today}}|{{$now | date: \"yyyy\"}}")
    instant, day, year = now["rendered"].split("|")
    assert instant.endswith("Z") and instant[10] == "T" and day == instant[:10] and year == day[:4], now
    assert now["resolved_tokens"] == ["$now", "$today", "$now | date: \"yyyy\""], now


def runs(base):
    workflow = chain("p62-functions", [
        transform("line", operation="template", output_field="line",
                  template="{{input.customer.name | trim | capitalize}} ({{input.customer.email | default: \"no email\"}}) "
                           "bought {{input.items | length}} items for "
                           "{{input.items | pluck: \"price\" | sum | round: 2}} on {{input.created | date: \"dd/MM/yyyy\"}}"),
        transform("kept", operation="template", output_field="kept",
                  template="{{input.customer.name | shout}} {{input.missing | upper}} {{line | length}}"),
        {"id": "each", "kind": "loop", "loop": {
            "items_path": "items", "item_var": "item", "mode": "sequential", "max_iterations": 10,
            "action_kind": "template", "continue_on_error": False,
            "template": "{\"sku\": \"{{item.sku | upper}}\", \"gross\": {{item.price | times: 2}}, "
                        "\"position\": {{index | plus: 1}}, \"plain\": \"{{item.sku}}\"}"}},
    ])
    save(base, workflow)
    run = run_to_end(base, "p62-functions", ORDER)
    assert run["state"] == "succeeded", run
    assert step(run, "line")["output"]["line"] == "Ana souza (no email) bought 2 items for 25.5 on 09/03/2026"
    # An unknown function and a function that does not apply are left as written.
    assert step(run, "kept")["output"]["kept"] == "{{input.customer.name | shout}} {{input.missing | upper}} 58"
    results = [item["output"] for item in step(run, "each")["output"]["results"]]
    assert results == [{"sku": "A-1", "gross": 10, "position": 1, "plain": "a-1"},
                       {"sku": "B-2", "gross": 41, "position": 2, "plain": "b-2"}], results

    # A value shaped like a key is never cut or rewritten by a function: the
    # token stays as written, and the step is refused as before for carrying a key.
    guarded = chain("p62-guarded", [
        transform("cut", operation="template", output_field="cut", template="{{input.label | upper}} {{input.key | slice: 3}}")])
    save(base, guarded)
    run = run_to_end(base, "p62-guarded", {"label": "ok", "key": KEY})
    assert run["state"] == "dead_letter", run
    cut = step(run, "cut")
    assert cut["failure"] == "invalid_output: transform output cannot include secret material", cut
    assert cut.get("output") is None, cut


def preflight(base):
    def variables_missing(template):
        graph = chain("p62-preflight", [transform("line", operation="template", output_field="line", template=template)])
        done = call(base, "/api/workflows/preflight", method="POST", payload={"workspace_id": "default", "graph": graph})
        return [check["message"] for check in done["checks"] if check["code"] == "missing_variable"]

    missing = variables_missing("{{vars.P62_REGION | upper}} {{ vars.P62_OTHER|default: \"x\" }}")
    assert len(missing) == 2 and all("|" not in message for message in missing), missing
    assert any("P62_REGION" in message for message in missing) and any("P62_OTHER" in message for message in missing)
    for key in ("P62_REGION", "P62_OTHER"):
        call(base, "/api/variables", method="POST", status=201,
             payload={"id": key.lower().replace("_", "-"), "key": key, "value": "eu", "description": "phase 62"})
    assert variables_missing("{{vars.P62_REGION | upper}} {{ vars.P62_OTHER|default: \"x\" }}") == []


def converter(base):
    def n8n(kind, name, parameters):
        return {"name": name, "type": f"n8n-nodes-base.{kind}", "typeVersion": 2, "position": [0, 0], "parameters": parameters}

    export = {"name": "Welcome", "nodes": [
        n8n("manualTrigger", "Go", {}),
        n8n("set", "Card", {"assignments": {"assignments": [
            {"name": "name", "value": "={{ $json.customer.name.trim().toUpperCase() }}"},
            {"name": "count", "value": "={{ $json.items.length }}"},
            {"name": "first", "value": "={{ $json.items[0].sku }}"},
            {"name": "tags", "value": "=Tags: {{ $json.customer.tags.join(', ') }}"},
            {"name": "stamp", "value": "={{ $now.toFormat('yyyy') }}"},
            {"name": "price", "value": "={{ $json.items[0].price.toFixed(2) }}"}]}})],
        "connections": {"Go": {"main": [[{"node": "Card", "type": "main", "index": 0}]]}}}
    done = call(base, "/api/integrations/n8n/convert", method="POST",
                payload={"workflow": export, "save": True, "workflow_id": "p62-welcome"})
    assert done["report"]["valid"] is True, done["report"]
    templates = {node["transform"]["output_field"]: node["transform"]["template"]
                 for node in done["workflow"]["nodes"] if node["kind"] == "transform"}
    assert templates == {
        "name": "{{input.customer.name | trim | upper}}", "count": "{{input.items | length}}",
        "first": "{{input.items.0.sku}}", "tags": "Tags: {{input.customer.tags | join: \", \"}}",
        "stamp": "{{$now | date: \"yyyy\"}}"}, templates
    reasons = " | ".join(item["reason"] for item in done["report"]["pending"])
    assert "written in UTC here" in reasons and "1 field(s) use an expression" in reasons, reasons

    stored = call(base, "/api/workflows/p62-welcome")["workflow"]
    stored["permission_mode"] = "full_access"
    call(base, "/api/workflows", method="POST", status=201, payload={"workflow": stored, "expected_revision": 1})
    run = run_to_end(base, "p62-welcome", ORDER)
    assert run["state"] == "succeeded", run
    last = step(run, done["workflow"]["nodes"][-1]["id"])["output"]
    assert (last["name"], last["count"], last["first"], last["tags"]) == ("ANA SOUZA", "2", "a-1", "Tags: vip, br"), last
    assert len(last["stamp"]) == 4 and last["stamp"].isdigit(), last


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase62.sqlite"
        with launch(test_binary(), database) as base:
            listed = catalog(base)
            previews(base, listed)
            runs(base)
            preflight(base)
            converter(base)
            assert call(base, "/api/system/health")["node_kind_count"] == 28
        connection = sqlite3.connect(database)
        try:
            assert connection.execute("PRAGMA user_version").fetchone()[0] == 72
        finally:
            connection.close()
    print(json.dumps({"studio_phase62_expression_functions": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
