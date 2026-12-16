"""Chromium acceptance for execution through a selected workflow node."""

import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from effects_smoke import sink
from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_conditions_smoke import node
from studio_workflow_wait_smoke import action_for_run
from workflow_call_smoke import child, parent
from workflow_partial_execution_smoke import document

VIEWPORTS = [(1440, 900), (390, 844)]
PARTIAL = "/api/workflows/partial-fixture/partial-runs"


def select_target(page, key):
    expect(page.locator("#workspace")).to_be_visible()
    target = node(page, key)
    expect(target).to_be_visible()
    target.press("Enter")
    expect(target).to_have_attribute("aria-pressed", "true")


def review(page):
    action = page.get_by_role("button", name="Run to selected node", exact=True)
    expect(action).to_be_enabled()
    action.press("Enter")
    confirm = page.get_by_role("button", name="Confirm partial run", exact=True)
    expect(confirm).to_be_focused()
    return confirm


def submit(page, path=PARTIAL):
    review(page)
    return action_for_run(page, "Confirm partial run", path)


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    initial = signin(base, "operator", tokens["operator"])
    call(base, "/api/workflows", token=initial, method="POST", status=201, payload={"workflow": document(314)})
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    select_target(page, "selected")
    scope = page.get_by_role("heading", name="Partial run", exact=True)
    partial = page.get_by_role("button", name="Run to selected node", exact=True)
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")
    sample = page.get_by_role("textbox", name="JSON object", exact=True)
    sample.fill("{}")
    skipped, body = submit(page)
    expect(scope).to_be_visible()
    expect(page.locator("#run-state")).to_have_text(f"#{skipped['run_id']} · succeeded")
    expect(page.locator("#run-partial-outcome")).to_have_text("Target skipped by a condition.")
    received = json.loads(body)
    assert received.pop("idempotency_key")
    assert received == {"revision":1, "target":"selected", "input":{}}
    expect(node(page, "other")).to_have_class("graph-node outside-partial-run")
    expect(node(page, "descendant")).to_have_class("graph-node outside-partial-run")

    sample.fill('{"enabled":null,"amount":1e0}')
    claimed, raw = submit(page)
    assert '"amount":1e0' in raw
    expect(page.locator("#run-state")).to_have_text(f"#{claimed['run_id']} · succeeded")
    expect(page.locator("#run-partial-target")).to_have_text("selected")
    expect(page.locator("#run-partial-revision")).to_have_text("1")
    expect(page.locator("#run-partial-outcome")).to_have_text("Target succeeded.")
    page.get_by_text("Nodes in this run", exact=True).press("Enter")
    included = page.get_by_role("list", name="Nodes in the partial run")
    expect(included.get_by_role("listitem")).to_have_count(3)
    expect(included).to_contain_text("selected")
    assert "other" not in included.text_content()
    page.get_by_text("Connections in this run", exact=True).press("Enter")
    connections = page.get_by_role("list", name="Connections in the partial run")
    expect(connections.get_by_role("listitem")).to_have_count(2)
    expect(connections).to_contain_text("gate · true → selected · main")
    result = call(base, f"/api/runs/{claimed['run_id']}", token=operator)
    assert result["partial"]["plan"]["nodes"] == ["gate", "selected", "start"]
    assert result["output"] == {"selected": {"enabled": None, "amount": 1.0, "value": 314}}
    assert type(result["output"]["selected"]["amount"]) is float
    expect(page.locator("#runs").get_by_role("button", name=f"#{claimed['run_id']} · partial to selected · succeeded",
                                             exact=True)).to_be_visible()
    replay, _ = action_for_run(page, "Replay partial run", f"/api/runs/{claimed['run_id']}/replay")
    expect(page.locator("#run-state")).to_have_text(f"#{replay['run_id']} · succeeded")
    replayed = call(base, f"/api/runs/{replay['run_id']}", token=operator)
    assert replayed["partial"] == result["partial"] and replayed["replay_of"] == result["id"]
    approval = page.get_by_text("Tool approval", exact=True)
    approval.press("Enter")
    expect(page.get_by_role("button", name="Request reservation")).to_be_disabled()
    expect(page.get_by_label("Completed run ID")).to_have_value("")
    whole, _ = action_for_run(page, "Run workflow", "/api/runs")
    expect(page.locator("#run-state")).to_have_text(f"#{whole['run_id']} · succeeded")
    expect(scope).to_be_hidden()
    expect(page.get_by_role("button", name="Request reservation")).to_be_enabled()
    expect(node(page, "descendant")).to_have_class("graph-node")
    whole_run = call(base, f"/api/runs/{whole['run_id']}", token=operator)
    assert "partial" not in whole_run and whole_run["output"]["descendant"]["value"] == "descendant"
    review(page)
    expect(page.locator("#run-partial-confirm-input")).to_have_text('{"enabled":null,"amount":1e0}')
    page.get_by_role("textbox", name="Workflow name", exact=True).fill("Unsaved change")
    expect(partial).to_be_disabled()
    expect(page.get_by_role("heading", name="Review partial run")).to_be_hidden()
    expect(page.get_by_text("Save a revision to run to this node.", exact=True)).to_be_visible()
    assert not errors, errors
    return claimed["run_id"]


def acknowledge_lost_response(page, base, operator):
    seen = []

    def lose_response(route):
        admitted = route.fetch()
        assert admitted.status == 202
        seen.append((admitted.json()["run_id"], route.request.post_data))
        route.abort("failed")

    page.route(f"**{PARTIAL}", lose_response, times=1)
    page.get_by_label("JSON object").fill('{"enabled":false,"sample":1.000}')
    review(page).press("Enter")
    expect(page.locator("#run-partial-feedback")).to_contain_text("No confirmation received")
    with page.expect_response(lambda response: response.url.endswith(PARTIAL)) as response:
        page.get_by_role("button", name="Retry confirmed partial run").press("Enter")
    reused = response.value
    assert reused.status == 200
    assert reused.request.post_data == seen[0][1]
    assert reused.request.post_data_json["target"] == "selected"
    assert reused.json()["run_id"] == seen[0][0]
    expect(page.locator("#run-state")).to_have_text(f"#{seen[0][0]} · succeeded")
    result = call(base, f"/api/runs/{seen[0][0]}", token=operator)
    assert type(result['output']['selected']['sample']) is float
    with page.expect_response(lambda response: response.url.endswith(PARTIAL)) as response:
        page.get_by_label("JSON object").fill('{"enabled":false,"sample":2}')
        review(page).press("Enter")
    revised = response.value
    assert revised.status == 202
    assert json.loads(revised.request.post_data)["idempotency_key"] != json.loads(seen[0][1])["idempotency_key"]
    expect(page.locator("#run-state")).to_have_text(f"#{revised.json()['run_id']} · succeeded")


def discard_stale_admissions(page, base, tokens):
    history = []
    # Delay startup after the graph exists, while the workspace is still hidden.
    page.route("**/api/workflows/partial-fixture/runs", lambda route: history.append(route), times=1)
    with page.expect_request("**/api/workflows/partial-fixture/runs"):
        operator = sign_in(page, base, tokens, "operator")
    expect(node(page, "selected")).to_be_attached()
    expect(page.locator("#workspace")).to_be_hidden()
    history[0].continue_()
    select_target(page, "selected")
    acknowledge_lost_response(page, base, operator)

    for swap in ("publication", "session"):
        held = []

        def hold(route):
            # The real SQLite admission completes before the operator leaves this view.
            accepted = route.fetch()
            assert accepted.status == 202
            held.append((route, accepted))
            page.locator("html").evaluate("element => element.dataset.testAdmission = 'received'")

        page.locator("html").evaluate("element => delete element.dataset.testAdmission")
        page.route(f"**{PARTIAL}", hold, times=1)
        review(page).press("Enter")
        expect(page.locator("html")).to_have_attribute("data-test-admission", "received")
        route, accepted = held[0]
        if swap == "publication":
            call(base, "/api/workflows", token=operator, method="POST", status=201,
                 payload={"workflow": document(123), "expected_revision": 1})
            page.locator("#workflows").get_by_role("button", name="Partial fixture").press("Enter")
            expect(page.locator("#status")).to_have_text("Opened revision 2.")
            select_target(page, "selected")
        else:
            page.get_by_role("button", name="Sign out", exact=True).press("Enter")
            expect(page.locator("#signin")).to_be_visible()
            sign_in(page, base, tokens, "alpha")
        route.fulfill(response=accepted)
        expect(page.get_by_role("heading", name="Review partial run")).to_be_hidden()
        expect(page.locator("#run-state")).to_have_text("Ready")
        expect(page.get_by_role("heading", name="Partial run", exact=True)).to_be_hidden()


def reopened_history(page, base, tokens, run_id):
    operator = sign_in(page, base, tokens, "operator")
    page.locator("#runs").get_by_role("button", name=f"#{run_id} · partial to selected · succeeded").press("Enter")
    expect(page.locator("#run-partial-revision")).to_have_text("1")
    expect(page.locator("#run-partial-outcome")).to_have_text("Target succeeded.")
    expect(page.locator("#replay-run")).to_have_text("Replay partial run")
    expect(page.locator("#effect-request")).to_be_disabled()
    return operator


def check_targets(page, base, tokens, operator):
    waiting = document(11) | {"id": "waiting", "name": "Waiting fixture"}
    waiting["nodes"].append({"id": "delay", "kind": "wait", "wait_ms": 30_000})
    waiting["edges"][1]["to"] = "delay"
    waiting["edges"].append({"from": "delay", "from_port": "main", "to": "selected", "to_port": "main"})
    for workflow in (child(314), parent(1), waiting):
        call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": workflow})
    page.reload()
    expect(page.locator("#signin")).to_be_visible()
    sign_in(page, base, tokens, "operator")
    catalog = page.locator("#workflows")
    catalog.get_by_role("button", name="Call pinned workflow").press("Enter")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("Call pinned workflow")
    select_target(page, "call")
    expect(page.get_by_text("This target depends on a subworkflow. Use a full run.")).to_be_visible()
    expect(page.locator("#run-partial-start")).to_be_disabled()
    catalog.get_by_role("button", name="Waiting fixture").press("Enter")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("Waiting fixture")
    select_target(page, "selected")
    page.get_by_label("JSON object").fill('{"enabled":true}')
    queued, _ = submit(page, "/api/workflows/waiting/partial-runs")
    expect(page.locator("#run-partial-outcome")).to_have_text("Target waiting.")
    page.get_by_text("Nodes in this run", exact=True).press("Enter")
    members = page.get_by_role("list", name="Nodes in the partial run")
    expect(members).to_contain_text("selected · waiting")
    expect(node(page, "descendant")).to_have_class("graph-node outside-partial-run")
    page.get_by_role("button", name="Cancel run", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{queued['run_id']} · cancelled")


def main():
    with TemporaryDirectory(prefix="reddington-studio-partial-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        socket = root / "effect.sock"
        policy = root / "effects.json"
        policy.write_text(json.dumps({"socket": str(socket), "replay_safe": True, "grants": [
            {"profile": "alpha", "workflow": "partial-fixture", "revision": 1,
             "tool": "local.reservation", "compensate": False},
        ]}))
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_EFFECTS_POLICY=str(policy))
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        with sink(socket) as peer:
            for width, height in VIEWPORTS:
                database = root / f"{width}.sqlite"
                with launch(test_binary(), database, stderr=subprocess.DEVNULL) as base:
                    page = browser.new_page(viewport={"width": width, "height": height},
                                            is_mobile=width < 500, has_touch=width < 500)
                    page.set_default_timeout(7_000)
                    run_id = exercise(page, base, tokens)
                    page.context.close()
                    if width >= 500:
                        page = browser.new_page(viewport={"width": width, "height": height})
                        discard_stale_admissions(page, base, tokens)
                        expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
                        expect(page.get_by_role("button", name="Run to selected node", exact=True)).to_be_hidden()
                        page.context.close()
                with launch(test_binary(), database, stderr=subprocess.DEVNULL) as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    operator = reopened_history(page, base, tokens, run_id)
                    if width >= 500:
                        check_targets(page, base, tokens, operator)
                    page.context.close()
            assert not peer.received
        print(json.dumps({"studio_workflow_partial_execution": "passed", "chromium": browser.version,
                          "viewports": VIEWPORTS, "replay_preserves_scope": True}))
        browser.close()


if __name__ == "__main__":
    main()
