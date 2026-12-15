"""Chromium acceptance for editing and running revisioned waits."""

from datetime import datetime
import json
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_conditions_smoke import node, save

TITLE = "Timed branch workflow"
DURATION = 2_500
VIEWPORTS = [(1440, 900), (390, 844)]


def create(page):
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill(TITLE)
    node(page, "result").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Condition", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Timed wait", exact=True).press("Enter")
    duration = page.get_by_label("Wait duration (milliseconds)", exact=True)
    expect(duration).to_be_focused()
    expect(duration).to_have_value("1000")
    duration.fill(str(DURATION))
    expect(page.get_by_label("Previous output", exact=True)).to_have_value("true")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    page.get_by_label("Set fields", exact=True).fill('{"decimal":1.0,"large":9007199254740993}')
    node(page, "step-1").press("Enter")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    page.get_by_label("Previous output", exact=True).press("End")
    page.get_by_label("Set fields", exact=True).fill('{"branch":"empty"}')
    node(page, "step-2").press("Enter")
    expect(page.locator('#wires path[data-branch="true"]')).to_have_count(1)
    expect(page.locator('#wires path[data-branch="false"]')).to_have_count(1)
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")


def action_for_run(page, button, path):
    with page.expect_response(lambda response: response.url.endswith(path)
                              and response.request.method == "POST") as response:
        page.get_by_role("button", name=button, exact=True).press("Enter")
    assert response.value.status == 202
    return response.value.json(), response.value.request.post_data


def sleeping(page, run):
    panel = page.get_by_role("status").filter(has=page.get_by_role("heading", name="Sleeping steps", exact=True))
    expect(panel).to_be_visible()
    expect(panel).to_contain_text("step-2 · Eligible at")
    expect(panel.locator("time")).to_have_attribute("datetime", re.compile(r"Z$"))
    expect(page.locator("#result")).to_contain_text('"state": "sleeping"')
    expect(page.locator("#run-state")).to_have_text(f"#{run} · running")
    return panel.locator("time").get_attribute("datetime")


def milliseconds(iso):
    return round(datetime.fromisoformat(iso).timestamp() * 1_000)


def verify_completed(page, base, operator, run_id, deadline):
    expect(page.locator("#run-state")).to_have_text(f"#{run_id} · succeeded")
    expect(page.locator("#run-waits")).to_be_hidden()
    expect(page.locator("#result")).to_contain_text('"timer_state": "resumed"')
    stream = page.locator("#events")
    for kind in ("step.wait_armed", "step.wait_elapsed"):
        event = stream.get_by_text(f"{kind} · step-2", exact=False)
        expect(event).to_have_count(1)
        expect(event.locator("time")).to_have_attribute("datetime", deadline)
    data = call(base, f"/api/runs/{run_id}", token=operator)
    assert data["revision"] == 1
    output = data["output"]["step-3"]
    assert type(output["decimal"]) is float and type(output["value"]) is float
    assert output["large"] == 9_007_199_254_740_993
    timer = next(step for step in data["steps"] if step["node_id"] == "step-2")
    assert timer["attempt"] == 1 and timer["wake_ms"] == milliseconds(deadline)
    events = call(base, f"/api/runs/{run_id}/events", token=operator)
    armed = next(event for event in events if event["kind"] == "step.wait_armed")
    assert armed["wake_ms"] - armed["time_ms"] == DURATION
    return data


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    create(page)
    saved, payload = save(page)
    document = saved["workflow"]
    identifier = document["id"]
    assert document["schema_version"] == 4 and saved["revision"] == 1
    assert '"decimal":1.0' in payload and '"large":9007199254740993' in payload
    assert {"from": "step-1", "from_port": "true", "to": "step-2"} in document["edges"]
    assert {"from": "step-2", "from_port": "main", "to": "step-3"} in document["edges"]
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    node(page, "step-2").press("Enter")
    duration = page.get_by_label("Wait duration (milliseconds)", exact=True)
    expect(duration).to_have_value(str(DURATION))
    for invalid in ("0", "86400001", "1.5", "1e2"):
        duration.fill(invalid)
        page.get_by_role("button", name="Save revision", exact=True).press("Enter")
        expect(page.locator("#status")).to_contain_text("whole wait duration")
        assert call(base, f"/api/workflows/{identifier}", token=operator)["revision"] == 1
    duration.fill(str(DURATION))
    page.get_by_role("textbox", name="JSON object", exact=True).fill('{"value":1e0}')
    queued, request = action_for_run(page, "Run workflow", "/api/runs")
    assert '"value":1e0' in request and queued["revision"] == 1
    original = queued["run_id"]
    deadline = sleeping(page, original)
    assert verify_completed(page, base, operator, original, deadline)["replay_of"] is None

    duration.fill("5000")
    modified, _ = save(page)
    assert modified["revision"] == 2
    page.get_by_role("button", name=f"#{original} · succeeded", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{original} · succeeded")
    replayed, _ = action_for_run(page, "Replay pinned revision", f"/api/runs/{original}/replay")
    replay = replayed["run_id"]
    second_deadline = sleeping(page, replay)
    assert milliseconds(second_deadline) > milliseconds(deadline)
    assert verify_completed(page, base, operator, replay, second_deadline)["replay_of"] == original

    queued, _ = action_for_run(page, "Run workflow", "/api/runs")
    assert queued["revision"] == 2
    cancelled = queued["run_id"]
    sleeping(page, cancelled)
    page.get_by_role("button", name="Cancel run", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{cancelled} · cancelled")
    expect(page.locator("#run-waits")).to_be_hidden()
    expect(page.locator("#result")).to_contain_text('"timer_state": "cancelled"')
    expect(page.locator("#events")).not_to_contain_text("step.wait_elapsed")
    assert errors == []


def old_browser_guard(chromium, base, tokens):
    page = chromium.new_page()
    page.add_init_script("Object.defineProperty(JSON, 'rawJSON', { value: undefined })")
    sign_in(page, base, tokens, "operator")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("New workflow")
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("without exact JSON number support")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("New workflow")
    page.context.close()


def upgrade_linear(page, base, tokens):
    operator = sign_in(page, base, tokens, "operator")
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill("Timed upgrade")
    legacy, _ = save(page)
    assert legacy["workflow"]["schema_version"] == 1 and legacy["revision"] == 1
    node(page, "result").press("Enter")
    page.get_by_role("button", name="＋ Timed wait", exact=True).press("Enter")
    timed, _ = save(page)
    assert timed["revision"] == 2 and timed["workflow"]["schema_version"] == 4
    assert [edge["from_port"] for edge in timed["workflow"]["edges"]] == ["main", "main"]
    identifier = legacy["workflow"]["id"]
    original = call(base, f"/api/workflows/{identifier}?revision=1", token=operator)
    assert original["workflow"] == legacy["workflow"]


def main():
    with TemporaryDirectory(prefix="reddington-studio-wait-") as directory, patch.dict(os.environ), sync_playwright() as app:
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
                    old_browser_guard(chromium, base, tokens)
                    upgrade_page = chromium.new_page()
                    upgrade_linear(upgrade_page, base, tokens)
                    upgrade_page.context.close()
        print(json.dumps({"studio_workflow_wait": "passed", "chromium": chromium.version, "viewports": VIEWPORTS}))
        chromium.close()


if __name__ == "__main__":
    main()
