"""Qualify IR v3 number types across raw HTTP, SQLite, worker and replay."""

import argparse
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run
from workflow_schedule_runtime_smoke import workflow


def raw(base, path, token, data, status):
    request = Request(base + path, data=data.encode(), method="POST",
                      headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
    try:
        response = urlopen(request, timeout=8)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status)
        assert response.headers["Cache-Control"] == "no-store"
        return json.loads(response.read())


def publication(op, literal, expected):
    document = {
        "schema_version": 3, "id": "branch", "name": "Branch numeric types",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "test", "kind": "condition", "predicate": {"path": ["value"], "op": op, "value": "literal"}},
                  {"id": "yes", "kind": "set", "fields": {"branch": "true"}},
                  {"id": "no", "kind": "set", "fields": {"branch": "false"}}],
        "edges": [{"from": "start", "to": "test", "from_port": "main"},
                  {"from": "test", "to": "yes", "from_port": "true"},
                  {"from": "test", "to": "no", "from_port": "false"}],
    }
    envelope = {"workflow": document}
    if expected:
        envelope["expected_revision"] = expected
    return json.dumps(envelope).replace('"literal"', literal)


def enqueue(base, operator, revision, literal):
    root = "{}" if literal is None else ('{"value":' + literal + "}")
    return raw(base, "/api/runs", operator,
               '{"workflow_id":"branch","revision":' + str(revision) + ',"input":' + root + '}', 202)["run_id"]


def assert_run(base, operator, run_id, revision, expected, literal):
    run = wait_run(base, operator, run_id)
    assert run["revision"] == revision
    keep, skip = ("yes", "no") if expected == "true" else ("no", "yes")
    assert list(run["output"]) == [keep] and run["output"][keep]["branch"] == expected
    steps = {item["node_id"]: item for item in run["steps"]}
    assert steps["test"]["chosen_port"] == expected
    assert (steps[skip]["state"], steps[skip]["attempt"], steps[skip]["output"], steps[skip]["skipped_by"]) == (
        "skipped", 0, None, "test",
    )
    if literal is None:
        assert "value" not in run["input"] and "value" not in steps["test"]["output"]
    else:
        original = json.loads(literal)
        if literal == "-0":
            original = -0.0
        persisted = run["input"]["value"]
        assert type(persisted) is type(original) and persisted == original, (literal, persisted, original)
        assert type(steps["test"]["output"]["value"]) is type(original)
    events = call(base, f"/api/runs/{run_id}/events", token=operator)
    decisions = [event for event in events if event["kind"] == "step.branch_selected"]
    assert len(decisions) == 1 and decisions[0]["branch"] == expected
    skipped = [event for event in events if event["kind"] == "step.skipped"]
    assert len(skipped) == 1 and skipped[0]["node_id"] == skip and skipped[0]["decision"] == "test"
    assert not any(event["kind"] == "step.claimed" and event["node_id"] == skip for event in events)
    return run


def studio_guard(base, tokens):
    from playwright.sync_api import expect, sync_playwright
    from studio_mcp_workflow_smoke import sign_in

    with sync_playwright() as app:
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        page = browser.new_page()
        page.add_init_script("Object.defineProperty(JSON, 'rawJSON', { value: undefined })")
        sign_in(page, base, tokens, "operator")
        expect(page.locator("#workflow-name")).to_have_value("Studio legacy workflow")
        page.get_by_role("button", name="Branch numeric types", exact=True).press("Enter")
        expect(page.locator("#status")).to_contain_text("without exact JSON number support")
        expect(page.locator("#workflow-name")).to_have_value("Studio legacy workflow")
        browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--studio", action="store_true", help="Also exercise the editor's guarded IR v3 open")
    args = parser.parse_args()
    cases = [
        ("eq", "1", [("1", "true"), ("1.0", "false"), ("1e0", "false"), ("true", "false"), ("null", "false"), (None, "false")]),
        ("gt", "9007199254740990", [("9007199254740991", "true"), ("9007199254740992", "false"),
                                      ("9007199254740990", "false"), ("9007199254740991.0", "false")]),
        ("lt", "-9007199254740990", [("-9007199254740991", "true"), ("-9007199254740992", "false"),
                                       ("-9007199254740990", "false"), ("-9007199254740991e0", "false")]),
        ("eq", "null", [("null", "true"), (None, "false"), ("false", "false")]),
        ("eq", "0", [("0", "true"), ("-0", "false"), ("-0.0", "false")]),
    ]
    with TemporaryDirectory(prefix="reddington-conditions-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for configuration in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(configuration, None)
        binary = test_binary()
        pending = []
        with launch(binary, database, worker_mode="external") as base:
            operator = signin(base, "operator", tokens["operator"])
            for invalid in ("1.0", "1e0", "9007199254740992", "-9007199254740992"):
                raw(base, "/api/workflows", operator, publication("eq", invalid, None), 400)
            for number, (op, literal, inputs) in enumerate(cases, start=1):
                posted = raw(base, "/api/workflows", operator, publication(op, literal, number - 1), 201)
                assert posted["revision"] == number and posted["workflow"]["schema_version"] == 3
                for value, expected in inputs:
                    run = enqueue(base, operator, number, value)
                    pending.append((run, number, expected, value))
            assert call(base, "/api/status", token=operator)["queued"] == len(pending)
        with launch(binary, database, worker_mode="external") as base, launch(binary, database, ("worker",)):
            operator = signin(base, "operator", tokens["operator"])
            for run, revision, expected, literal in pending:
                assert_run(base, operator, run, revision, expected, literal)
            for original, revision, expected, literal in pending[:3]:
                request = call(base, f"/api/runs/{original}/replay", token=operator, method="POST", status=202)
                replayed = assert_run(base, operator, request["run_id"], revision, expected, literal)
                assert replayed["replay_of"] == original
            if args.studio:
                legacy = workflow(11) | {"name": "Studio legacy workflow"}
                call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": legacy})
                studio_guard(base, tokens)
    print(json.dumps({"workflow_conditions": "passed", "raw_http_cases": sum(len(entry[2]) for entry in cases),
                      "replays": 3, "studio_guard": "passed" if args.studio else "not_run"}))


if __name__ == "__main__":
    main()
