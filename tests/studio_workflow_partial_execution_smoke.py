"""Chromium acceptance for execution through a selected workflow node."""

import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_conditions_smoke import node
from studio_workflow_wait_smoke import action_for_run
from workflow_partial_execution_smoke import document

VIEWPORTS = [(1440, 900), (390, 844)]


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    initial = signin(base, "operator", tokens["operator"])
    call(base, "/api/workflows", token=initial, method="POST", status=201, payload={"workflow": document(314)})
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    target = node(page, "selected")
    target.press("Enter")
    scope = page.get_by_role("heading", name="Partial run", exact=True)
    partial = page.get_by_role("button", name="Run to selected node", exact=True)
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")
    sample = page.get_by_role("textbox", name="JSON object", exact=True)
    sample.fill("{}")
    url = "/api/workflows/partial-fixture/partial-runs"
    skipped, body = action_for_run(page, "Run to selected node", url)
    expect(scope).to_be_visible()
    expect(page.locator("#run-state")).to_have_text(f"#{skipped['run_id']} · succeeded")
    expect(page.locator("#run-partial-outcome")).to_have_text("Target skipped by a condition.")
    assert json.loads(body) == {"revision":1, "target":"selected", "input":{}}
    expect(node(page, "other")).to_have_class("graph-node outside-partial-run")
    expect(node(page, "descendant")).to_have_class("graph-node outside-partial-run")

    sample.fill('{"enabled":null,"amount":1e0}')
    claimed, raw = action_for_run(page, "Run to selected node", url)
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
    whole, _ = action_for_run(page, "Run workflow", "/api/runs")
    expect(page.locator("#run-state")).to_have_text(f"#{whole['run_id']} · succeeded")
    expect(scope).to_be_hidden()
    expect(node(page, "descendant")).to_have_class("graph-node")
    whole_run = call(base, f"/api/runs/{whole['run_id']}", token=operator)
    assert "partial" not in whole_run and whole_run["output"]["descendant"]["value"] == "descendant"
    page.get_by_role("textbox", name="Workflow name", exact=True).fill("Unsaved change")
    expect(partial).to_be_disabled()
    expect(page.get_by_text("Save a revision to run to this node.", exact=True)).to_be_visible()
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-partial-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            with launch(test_binary(), root / f"{width}.sqlite", stderr=subprocess.DEVNULL) as base:
                page = browser.new_page(viewport={"width": width, "height": height},
                                        is_mobile=width < 500, has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens)
                page.context.close()
                page = browser.new_page(viewport={"width": width, "height": height})
                sign_in(page, base, tokens, "alpha")
                expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
                expect(page.get_by_role("button", name="Run to selected node", exact=True)).to_be_hidden()
                page.context.close()
        print(json.dumps({"studio_workflow_partial_execution": "passed", "chromium": browser.version,
                          "viewports": VIEWPORTS, "replay_preserves_scope": True}))
        browser.close()


if __name__ == "__main__":
    main()
