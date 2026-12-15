"""Chromium acceptance for ordered join ports, branching and pinned replay."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_conditions_smoke import node, save
from studio_workflow_wait_smoke import action_for_run

TITLE = "Named join workflow"
VIEWPORTS = [(1440, 900), (390, 844)]


def row(page, index):
    return page.get_by_role("group", name=f"Input {index}", exact=True)


def name(page, index):
    return row(page, index).get_by_label("Port name", exact=True)


def source(page, index):
    return row(page, index).get_by_role("combobox", name="Source output", exact=True)


def create(page):
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill(TITLE)
    node(page, "result").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Condition", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Join branches", exact=True).press("Enter")
    expect(name(page, 1)).to_be_focused()
    expect(source(page, 1)).to_have_value("step-1:true")
    expect(row(page, 1).get_by_role("button", name="Remove input", exact=True)).to_be_disabled()
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Connect step-2 · second to a source output.")
    name(page, 1).fill("second")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("distinct port names")
    name(page, 1).fill("selected")
    name(page, 2).fill("alternate")
    source(page, 2).press("End")
    expect(source(page, 2)).to_have_value("step-1:false")
    row(page, 2).get_by_role("button", name="Move earlier", exact=True).press("Enter")
    expect(name(page, 1)).to_be_focused()
    expect(name(page, 1)).to_have_value("alternate")
    expect(source(page, 1)).to_have_value("step-1:false")
    page.get_by_role("button", name="Add input", exact=True).press("Enter")
    expect(name(page, 3)).to_be_focused()
    source(page, 3).select_option("trigger:main")
    row(page, 3).get_by_role("button", name="Remove input", exact=True).press("Enter")
    expect(row(page, 3)).to_have_count(0)
    page.get_by_role("button", name="＋ Timed wait", exact=True).press("Enter")
    page.get_by_label("Wait duration (milliseconds)", exact=True).fill("1")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    page.get_by_label("Set fields", exact=True).fill('{"decimal":1.0,"large":9007199254740993}')
    node(page, "step-2").press("Enter")
    expect(source(page, 1).locator('option[value^="step-2:"]')).to_have_count(0)
    expect(source(page, 1).locator('option[value^="step-3:"]')).to_have_count(0)
    expect(source(page, 1).locator('option[value^="step-4:"]')).to_have_count(0)
    expect(page.locator('#wires path[data-branch="false"][data-to-port="alternate"]')).to_have_count(1)
    expect(page.locator('#wires path[data-branch="true"][data-to-port="selected"]')).to_have_count(1)
    expect(node(page, "step-2").locator('[data-port="alternate"]')).to_have_text("alternate")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")


def inspect(page, base, operator, run, revision, expected):
    expect(page.locator("#run-state")).to_have_text(f"#{run} · succeeded")
    events = page.locator("#events").get_by_text("step.join_ready · step-2", exact=True)
    expect(events).to_have_count(1)
    result = page.locator("#result")
    expect(result).to_contain_text('"state": "produced"')
    expect(result).to_contain_text('"state": "skipped"')
    outcome = call(base, f"/api/runs/{run}", token=operator)
    assert outcome["revision"] == revision
    value = outcome["output"]["step-4"]
    assert value["inputs"] == expected
    assert type(value["decimal"]) is float and value["large"] == 9_007_199_254_740_993
    return outcome


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    create(page)
    saved, payload = save(page)
    spec = saved["workflow"]
    assert spec["schema_version"] == 5 and saved["revision"] == 1
    assert next(item for item in spec["nodes"] if item["kind"] == "join")["inputs"] == ["alternate", "selected"]
    assert '"decimal":1.0' in payload and '"large":9007199254740993' in payload
    assert all("to_port" in edge for edge in spec["edges"])
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    node(page, "step-2").press("Enter")
    expect(name(page, 1)).to_have_value("alternate")
    expect(source(page, 2)).to_have_value("step-1:true")
    page.get_by_role("textbox", name="JSON object", exact=True).fill('{"value":1e0}')
    accepted, request = action_for_run(page, "Run workflow", "/api/runs")
    assert '"value":1e0' in request
    original = accepted["run_id"]
    first = [{"port": "alternate", "state": "skipped"}, {"port": "selected", "state": "produced", "value": {"value": 1.0}}]
    outcome = inspect(page, base, operator, original, 1, first)
    assert type(outcome["output"]["step-4"]["inputs"][1]["value"]["value"]) is float

    row(page, 2).get_by_role("button", name="Move earlier", exact=True).press("Enter")
    updated, _ = save(page)
    assert updated["revision"] == 2
    page.get_by_role("textbox", name="JSON object", exact=True).fill("{}")
    accepted, _ = action_for_run(page, "Run workflow", "/api/runs")
    second = [{"port": "selected", "state": "skipped"}, {"port": "alternate", "state": "produced", "value": {}}]
    inspect(page, base, operator, accepted["run_id"], 2, second)

    page.get_by_role("button", name=f"#{original} · succeeded", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{original} · succeeded")
    replayed, _ = action_for_run(page, "Replay pinned revision", f"/api/runs/{original}/replay")
    assert inspect(page, base, operator, replayed["run_id"], 1, first)["replay_of"] == original
    assert errors == []


def old_browser(chromium, base, tokens):
    page = chromium.new_page()
    page.add_init_script("Object.defineProperty(JSON, 'rawJSON', { value: undefined })")
    sign_in(page, base, tokens, "operator")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("New workflow")
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("workflows with named inputs in browsers without exact JSON number support")
    page.context.close()


def upgrade_and_reconnect(chromium, base, tokens):
    page = chromium.new_page()
    operator = sign_in(page, base, tokens, "operator")
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill("Join upgrade")
    page.get_by_role("button", name="＋ Timed wait", exact=True).press("Enter")
    older, _ = save(page)
    assert older["workflow"]["schema_version"] == 4 and older["revision"] == 1

    node(page, "result").press("Enter")
    page.get_by_role("button", name="＋ Join branches", exact=True).press("Enter")
    source(page, 2).select_option("step-2:main")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    updated, _ = save(page)
    assert updated["workflow"]["schema_version"] == 5 and updated["revision"] == 2
    identifier = older["workflow"]["id"]
    original = call(base, f"/api/workflows/{identifier}?revision=1", token=operator)
    assert original["workflow"] == older["workflow"]
    assert all("to_port" in edge for edge in updated["workflow"]["edges"])

    node(page, "step-3").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    node(page, "step-4").press("Enter")
    previous = page.get_by_role("combobox", name="Previous node", exact=True)
    expect(previous).to_have_value("")
    previous.press("End")
    expect(previous).to_have_value("step-2")
    repaired, _ = save(page)
    assert repaired["revision"] == 3 and repaired["workflow"]["schema_version"] == 5
    assert {"from": "step-2", "from_port": "main", "to": "step-4", "to_port": "main"} in repaired["workflow"]["edges"]
    page.context.close()


def main():
    with TemporaryDirectory(prefix="reddington-studio-join-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for key in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(key, None)
        chromium = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                       args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            with launch(test_binary(), root / f"{width}.sqlite") as base:
                page = chromium.new_page(viewport={"width": width, "height": height}, is_mobile=width < 500,
                                         has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens)
                page.context.close()
                if width == 1440:
                    old_browser(chromium, base, tokens)
                    upgrade_and_reconnect(chromium, base, tokens)
        print(json.dumps({"studio_workflow_join": "passed", "chromium": chromium.version, "viewports": VIEWPORTS}))
        chromium.close()


if __name__ == "__main__":
    main()
