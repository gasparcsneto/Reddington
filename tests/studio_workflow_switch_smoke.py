"""Chromium acceptance for ordered named routes, typed ports and scoped replay."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import call, auth_file
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_conditions_smoke import node
from studio_workflow_portability_smoke import upload
from studio_workflow_wait_smoke import action_for_run

VIEWPORTS = [(1440, 900), (390, 844)]


def edit(field, value):
    field.fill(value)
    field.press("Tab")


def edit_rule(group, port, threshold):
    edit(group.get_by_label("Route name"), port)
    edit(group.get_by_label("Field path (JSON list)"), '["score"]')
    group.get_by_label("Comparison").select_option("gt")
    edit(group.get_by_label("Compare with (JSON)"), str(threshold))


def show_choice(page, run, route):
    expect(page.locator("#run-state")).to_have_text(f"#{run['run_id']} · succeeded")
    expect(page.get_by_role("list", name="Selected named routes")).to_contain_text(f"step-2 · {route}")
    expect(page.locator("#events")).to_contain_text(f"step.route_selected · step-2 · {route}")


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#revision-label")).to_have_text("Draft")
    node(page, "trigger").press("Enter")
    page.get_by_role("button", name="＋ Switch", exact=True).press("Enter")
    rule_one = page.get_by_role("group", name="Rule 1", exact=True)
    rule_two = page.get_by_role("group", name="Rule 2", exact=True)
    expect(rule_one.get_by_label("Route name")).to_be_focused()
    edit_rule(rule_one, "critical", 90)
    page.get_by_role("button", name="Add rule", exact=True).press("Enter")
    edit_rule(rule_two, "review", 60)
    edit(page.get_by_label("Fallback route"), "routine")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    expect(page.get_by_label("Source route")).to_have_value("critical")
    edit(page.get_by_label("Set fields", exact=True), '{"lane":"critical"}')
    node(page, "step-2").press("Enter")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    page.get_by_label("Source route").select_option("review")
    edit(page.get_by_label("Set fields", exact=True), '{"lane":"review"}')
    node(page, "step-2").press("Enter")
    rule_two.get_by_role("button", name="Remove rule").press("Enter")
    expect(page.locator("#switch-validation")).to_contain_text("Reconnect the destinations")
    edit(rule_one.get_by_label("Route name"), "priority")
    expect(page.locator('#wires [data-from-route="priority"]')).to_have_count(1)
    expect(page.locator('#wires [data-from-route="critical"]')).to_have_count(0)
    edit(page.get_by_label("Fallback route"), "main")
    expect(page.locator("#switch-validation")).to_contain_text("Use distinct route names")
    edit(page.get_by_label("Fallback route"), "routine")
    expect(page.locator("#switch-validation")).to_have_text("")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Saved revision 1.")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")

    workflow_id = call(base, "/api/workflows", token=operator)[0]["id"]
    original = call(base, f"/api/workflows/{workflow_id}", token=operator)
    assert original["workflow"]["schema_version"] == 9
    assert [rule["port"] for rule in original["workflow"]["nodes"][2]["routes"]] == ["priority", "review"]
    assert [edge["from_route"] for edge in original["workflow"]["edges"] if "from_route" in edge] == ["priority", "review"]
    sample = page.get_by_role("textbox", name="JSON object", exact=True)
    sample.fill('{"score":95,"typed":1e0}')
    whole, body = action_for_run(page, "Run workflow", "/api/runs")
    assert '"typed":1e0' in body
    show_choice(page, whole, "priority")
    expect(page.locator('#wires [data-from-route="priority"]')).to_have_attribute("data-route-state", "selected")
    expect(page.locator('#wires [data-from-route="review"]')).to_have_attribute("data-route-state", "skipped")
    data = call(base, f"/api/runs/{whole['run_id']}", token=operator)
    assert data["output"]["step-3"]["lane"] == "critical" and type(data["output"]["step-3"]["typed"]) is float

    node(page, "step-2").press("Enter")
    rule_two.get_by_role("button", name="Move earlier").press("Enter")
    expect(rule_one.get_by_label("Route name")).to_have_value("review")
    expect(page.locator('#wires [data-from-route="priority"]')).to_have_attribute("data-route-state", "")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Saved revision 2.")
    node(page, "step-4").press("Enter")
    page.get_by_role("button", name="Run to selected node", exact=True).press("Enter")
    partial, _ = action_for_run(page, "Confirm partial run", f"/api/workflows/{workflow_id}/partial-runs")
    show_choice(page, partial, "review")
    expect(page.locator('#wires [data-from-route="priority"]')).to_have_attribute("data-route-state", "outside")
    expect(page.locator('#wires [data-from-route="review"]')).to_have_attribute("data-route-state", "selected")
    expect(page.locator("#run-partial-outcome")).to_have_text("Target succeeded.")
    page.get_by_text("Connections in this run", exact=True).press("Enter")
    expect(page.get_by_role("list", name="Connections in the partial run")).to_contain_text("step-2 · review → step-4 · main")
    reopened, _ = action_for_run(page, "Replay partial run", f"/api/runs/{partial['run_id']}/replay")
    show_choice(page, reopened, "review")
    view = call(base, f"/api/runs/{reopened['run_id']}", token=operator)
    assert view["revision"] == 2 and view["replay_of"] == partial["run_id"]

    sample.fill('{"score":55}')
    safe, _ = action_for_run(page, "Run workflow", "/api/runs")
    show_choice(page, safe, "routine")
    result = call(base, f"/api/runs/{safe['run_id']}", token=operator)
    assert result["output"]["step-2"] == {"score":55}
    node(page, "step-2").press("Enter")
    page.get_by_role("button", name="＋ Transform", exact=True).press("Enter")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Saved revision 3.")
    assert call(base, f"/api/workflows/{workflow_id}", token=operator)["workflow"]["schema_version"] == 9
    node(page, "step-2").press("Enter")
    page.get_by_role("button", name="＋ Join branches", exact=True).press("Enter")
    second_input = page.get_by_role("group", name="Input 2", exact=True)
    second_input.get_by_label("Source output").select_option("step-2:routine")
    joined, _ = action_for_run(page, "Run workflow", "/api/runs")
    show_choice(page, joined, "routine")
    view = call(base, f"/api/runs/{joined['run_id']}", token=operator)
    assert view["output"]["step-6"]["inputs"] == [
        {"port":"first", "state":"skipped"}, {"port":"second", "state":"produced", "value":{"score":55}},
    ]

    page.get_by_text("Workflow import and export", exact=True).press("Enter")
    page.get_by_label("Revision to export").fill("1")
    with page.expect_download() as exported:
        page.get_by_role("button", name="Download bundle").press("Enter")
    upload(page, exported.value.path().read_bytes())
    page.get_by_label("Destination namespace").fill("named")
    page.get_by_role("button", name="Preview import").press("Enter")
    page.get_by_role("button", name="Import publications").press("Enter")
    expect(page.locator("#bundle-import-status")).to_contain_text("Imported 1 publication")
    page.get_by_role("button", name="Open imported workflow").press("Enter")
    expect(page.locator("#revision-label")).to_have_text("Revision 1")
    expect(page.locator("#run-state")).to_have_text("Ready")
    assert call(base, "/api/workflows/named-01/runs", token=operator) == []
    node(page, "step-2").press("Enter")
    expect(rule_one.get_by_label("Route name")).to_have_value("priority")
    expect(page.locator('#wires [data-from-route="review"]')).to_have_count(1)
    sample.fill('{"score":95}')
    imported, _ = action_for_run(page, "Run workflow", "/api/runs")
    show_choice(page, imported, "priority")
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-switch-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            with launch(test_binary(), root / f"{width}.sqlite") as base:
                page = browser.new_page(viewport={"width":width, "height":height}, is_mobile=width < 500,
                                        has_touch=width < 500, accept_downloads=True)
                page.set_default_timeout(8_000)
                exercise(page, base, tokens)
                page.context.close()
        print(json.dumps({"studio_workflow_switch": "passed", "chromium": browser.version, "viewports": VIEWPORTS,
                          "pinned_partial_replay": True, "wired_names_preserved": True}))
        browser.close()


if __name__ == "__main__":
    main()
