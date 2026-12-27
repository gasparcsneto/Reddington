"""Condition nodes with the later comparisons and several tests at once: the
branch a run takes, what a save refuses, old workflows, and the n8n converter."""

import json
import urllib.error
import urllib.request
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, max_schema, test_binary
from studio_phase60_stop_and_respond_smoke import call, run_to_end, save, step

TESTS_SCHEMA = 32


def branching(workflow_id, predicate, schema=TESTS_SCHEMA):
    return {
        "schema_version": schema, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "check", "kind": "condition", "predicate": predicate},
            {"id": "yes", "kind": "set", "fields": {"went": "yes"}},
            {"id": "no", "kind": "set", "fields": {"went": "no"}},
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "check", "to_port": "main"},
            {"from": "check", "from_port": "true", "to": "yes", "to_port": "main"},
            {"from": "check", "from_port": "false", "to": "no", "to_port": "main"},
        ]}


def unreadable(base, workflow):
    """The status of a save whose body is not a workflow (the answer is not JSON)."""
    body = json.dumps({"workflow": workflow, "expected_revision": None}).encode()
    request = urllib.request.Request(base + "/api/workflows", data=body, method="POST",
                                     headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code


def went(base, workflow_id, payload):
    run = run_to_end(base, workflow_id, payload)
    assert run["state"] == "succeeded", run
    taken = [name for name in ("yes", "no") if step(run, name)["state"] == "succeeded"]
    skipped = [name for name in ("yes", "no") if step(run, name)["state"] == "skipped"]
    assert len(taken) == 1 and len(skipped) == 1, run["steps"]
    return taken[0]


def check_comparisons(base):
    order = {"name": "Ana Lima", "tags": ["vip", 7], "total": 120, "note": "", "meta": {"lang": "pt"}}
    cases = [
        ({"op": "missing", "path": ["coupon"]}, "yes"),
        ({"op": "missing", "path": ["name"]}, "no"),
        ({"op": "ne", "path": ["name"], "value": "Bo"}, "yes"),
        ({"op": "ne", "path": ["total"], "value": 120}, "no"),
        ({"op": "gte", "path": ["total"], "value": 120}, "yes"),
        ({"op": "gte", "path": ["total"], "value": 121}, "no"),
        ({"op": "lte", "path": ["total"], "value": 119}, "no"),
        ({"op": "contains", "path": ["tags"], "value": "vip"}, "yes"),
        ({"op": "contains", "path": ["name"], "value": "lima"}, "no"),
        ({"op": "contains", "path": ["meta"], "value": "lang"}, "yes"),
        ({"op": "not_contains", "path": ["name"], "value": "Bo"}, "yes"),
        ({"op": "starts_with", "path": ["name"], "value": "Ana"}, "yes"),
        ({"op": "ends_with", "path": ["name"], "value": "Ana"}, "no"),
        ({"op": "matches", "path": ["name"], "value": "A?a L*"}, "yes"),
        ({"op": "empty", "path": ["note"]}, "yes"),
        ({"op": "empty", "path": ["coupon"]}, "yes"),
        ({"op": "not_empty", "path": ["tags"]}, "yes"),
        ({"op": "not_empty", "path": ["note"]}, "no"),
    ]
    for index, (predicate, expected) in enumerate(cases):
        workflow_id = f"p80-one-{index}"
        save(base, branching(workflow_id, predicate))
        assert went(base, workflow_id, order) == expected, (predicate, expected)


def check_groups(base):
    tests = [{"op": "eq", "path": ["state"], "value": "paid"},
             {"op": "gte", "path": ["total"], "value": 100},
             {"op": "contains", "path": ["tags"], "value": "vip"}]
    save(base, branching("p80-all", {"op": "all", "tests": tests}))
    save(base, branching("p80-any", {"op": "any", "tests": tests}))
    for payload, every, one in [
        ({"state": "paid", "total": 100, "tags": ["vip"]}, "yes", "yes"),
        ({"state": "paid", "total": 99, "tags": ["vip"]}, "no", "yes"),
        ({"state": "open", "total": 5, "tags": []}, "no", "no"),
        ({"other": 1}, "no", "no"),
    ]:
        assert went(base, "p80-all", payload) == every, payload
        assert went(base, "p80-any", payload) == one, payload
    # The run records which way the condition went, as it always has.
    run = run_to_end(base, "p80-all", {"state": "paid", "total": 100, "tags": ["vip"]})
    kinds = [(event["kind"], event.get("branch")) for event in call(base, f"/api/runs/{run['id']}/events")]
    assert ("step.branch_selected", "true") in kinds, kinds
    assert step(run, "no")["skipped_by"] == "check", step(run, "no")


def check_refusals(base):
    test = {"op": "exists", "path": ["a"]}
    # The later comparisons need their schema, with the version said.
    for predicate in ({"op": "ne", "path": ["a"], "value": 1}, {"op": "all", "tests": [test]}):
        refused = save(base, branching("p80-old-doc", predicate, schema=TESTS_SCHEMA - 1), status=400)
        assert f"requires workflow schema_version {TESTS_SCHEMA}" in refused["message"], refused
    for predicate, reason in (
        ({"op": "all", "tests": []}, "a condition takes 1 to 16 tests"),
        ({"op": "any", "tests": [test] * 17}, "a condition takes 1 to 16 tests"),
        ({"op": "all", "tests": [{"op": "any", "tests": [test]}]}, "not a group of tests"),
        ({"op": "starts_with", "path": ["a"], "value": ""}, "invalid condition literal"),
        ({"op": "contains", "path": ["a"], "value": [1]}, "invalid condition literal"),
        ({"op": "all", "tests": [{"op": "eq", "path": [], "value": 1}]}, "invalid condition path"),
    ):
        refused = save(base, branching("p80-refused", predicate), status=400)
        assert reason in refused["message"], (predicate, refused)
    # A value of the wrong kind, a value where none belongs and an unknown
    # comparison do not read as a workflow at all.
    for predicate in ({"op": "gte", "path": ["a"], "value": "5"}, {"op": "empty", "path": ["a"], "value": 1},
                      {"op": "between", "path": ["a"], "value": 1}):
        assert unreadable(base, branching("p80-refused", predicate)) == 422, predicate
    save(base, branching("p80-sixteen", {"op": "any", "tests": [test] * 16}))
    # A workflow written before this schema reads and runs as it did.
    save(base, branching("p80-before", {"op": "gt", "path": ["total"], "value": 100}, schema=26))
    assert went(base, "p80-before", {"total": 101}) == "yes"
    assert went(base, "p80-before", {"total": 100}) == "no"
    assert call(base, "/api/system/health")["schema_version"] == max_schema() >= TESTS_SCHEMA


def check_converter(base):
    def test(left, operation, right, kind="string"):
        return {"leftValue": left, "rightValue": right, "operator": {"type": kind, "operation": operation}}

    def converted(conditions):
        export = {"name": "Checked", "nodes": [
            {"name": "Go", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
            {"name": "Check", "type": "n8n-nodes-base.if", "parameters": {"conditions": conditions}},
            {"name": "Yes", "type": "n8n-nodes-base.set", "parameters": {}},
            {"name": "No", "type": "n8n-nodes-base.set", "parameters": {}}],
            "connections": {"Go": {"main": [[{"node": "Check", "type": "main", "index": 0}]]},
                            "Check": {"main": [[{"node": "Yes", "type": "main", "index": 0}],
                                               [{"node": "No", "type": "main", "index": 0}]]}}}
        done = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
        assert done["report"]["valid"] is True, done["report"]
        return done

    done = converted({"combinator": "and", "conditions": [
        test("={{ $json.state }}", "equals", "paid"),
        test("={{ $json.total }}", "gte", 100, "number"),
        test("={{ $json.email }}", "notContains", "@test."),
        test("={{ $json.name }}", "startsWith", "Ana"),
    ]})
    workflow = done["workflow"]
    check = next(node for node in workflow["nodes"] if node["id"] == "check")
    assert workflow["schema_version"] == TESTS_SCHEMA and check["kind"] == "condition", workflow
    assert check["predicate"]["op"] == "all" and len(check["predicate"]["tests"]) == 4, check
    assert done["report"]["placeholders"] == 0, done["report"]
    save(base, {**workflow, "id": "p80-converted", "permission_mode": "full_access"})
    order = {"state": "paid", "total": 100, "email": "ana@shop.example", "name": "Ana Lima"}
    assert went(base, "p80-converted", order) == "yes"
    assert went(base, "p80-converted", {**order, "email": "ana@test.example"}) == "no"
    assert went(base, "p80-converted", {**order, "total": 99}) == "no"

    either = converted({"combinator": "or", "conditions": [
        test("={{ $json.a }}", "equals", "x"), test("={{ $json.file }}", "endsWith", ".pdf")]})
    assert next(n for n in either["workflow"]["nodes"] if n["id"] == "check")["predicate"]["op"] == "any"
    # One old comparison keeps the schema an older runtime reads.
    plain = converted({"conditions": [test("={{ $json.state }}", "equals", "paid")]})
    assert plain["workflow"]["schema_version"] < TESTS_SCHEMA, plain["workflow"]["schema_version"]
    # A test that cannot be said here keeps the node a placeholder, with the reason.
    kept = converted({"combinator": "and", "conditions": [
        test("={{ $json.state }}", "equals", "paid"), test("={{ $json.a }}", "regex", "^a")]})
    assert kept["report"]["placeholders"] == 1, kept["report"]
    assert "rebuild it on a condition node" in str(kept["report"]["pending"]), kept["report"]


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        with launch(binary, Path(tmp) / "phase80.sqlite") as base:
            check_comparisons(base)
            check_groups(base)
            check_refusals(base)
            check_converter(base)
    print("phase 80 condition tests smoke passed")


if __name__ == "__main__":
    main()
