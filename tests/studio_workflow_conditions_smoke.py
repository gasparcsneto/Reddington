"""Chromium coverage for graph editing, exact JSON and durable conditions."""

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

VIEWPORTS = [(1440, 900), (390, 844)]
TITLE = "Typed condition workflow"


def node(page, key):
    return page.locator(f'#nodes button[data-node="{key}"]')


def enable_condition(page):
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill(TITLE)
    node(page, "result").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Condition", exact=True).press("Enter")
    path = page.get_by_label("Field path (JSON list)", exact=True)
    expect(path).to_be_focused()
    path.fill('["value"]')
    comparison = page.get_by_label("Comparison", exact=True)
    comparison.press("Home")
    comparison.press("ArrowDown")
    expect(comparison).to_have_value("eq")
    page.get_by_label("Compare with (JSON)", exact=True).fill("1")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    fields = page.get_by_label("Set fields", exact=True)
    fields.fill('{"route":"true","decimal":1.0,"large":9007199254740993}')
    node(page, "step-1").press("Enter")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    port = page.get_by_label("Previous output", exact=True)
    expect(port).to_have_value("true")
    port.press("End")
    expect(port).to_have_value("false")
    fields.fill('{"route":"false","exponent":1e0}')
    node(page, "step-1").press("Enter")
    expect(page.locator('#wires path[data-branch="true"]')).to_have_count(1)
    expect(page.locator('#wires path[data-branch="false"]')).to_have_count(1)
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")


def save(page):
    with page.expect_response(lambda response: response.url.endswith("/api/workflows")
                              and response.request.method == "POST") as response:
        page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    assert response.value.status == 201
    return response.value.json(), response.value.request.post_data


def trigger(page, raw):
    page.get_by_role("textbox", name="JSON object", exact=True).fill('{"value":' + raw + '}')
    with page.expect_response(lambda response: response.url.endswith("/api/runs")
                              and response.request.method == "POST") as response:
        page.get_by_role("button", name="Run workflow", exact=True).press("Enter")
    assert response.value.status == 202
    assert re.search(r'"value":\s*' + re.escape(raw) + r'(?=[,}])', response.value.request.post_data)
    result = response.value.json()
    expect(page.locator("#run-state")).to_have_text(f"#{result['run_id']} · succeeded")
    return result["run_id"]


def outcome(page, base, operator, run_id, revision, branch):
    run = call(base, f"/api/runs/{run_id}", token=operator)
    assert run["revision"] == revision
    by_node = {step["node_id"]: step for step in run["steps"]}
    assert by_node["step-1"]["chosen_port"] == branch
    skipped = by_node["step-3" if branch == "true" else "step-2"]
    assert skipped["state"] == "skipped" and skipped["attempt"] == 0 and skipped["skipped_by"] == "step-1"
    assert list(run["output"]) == ["step-2" if branch == "true" else "step-3"]
    expect(page.locator("#result")).to_contain_text(f'"chosen_port": "{branch}"')
    expect(page.locator("#result")).to_contain_text('"skipped_by": "step-1"')
    expect(page.locator("#events")).to_contain_text(f"step.branch_selected · step-1 · {branch.title()}")
    return run


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    enable_condition(page)
    saved, payload = save(page)
    identity = saved["workflow"]["id"]
    assert saved["revision"] == 1 and saved["workflow"]["schema_version"] == 3
    assert '"decimal":1.0' in payload and '"exponent":1e0' in payload and '"large":9007199254740993' in payload
    expect(page.locator("#revision-label")).to_have_text("Revision 1")
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    node(page, "step-2").press("Enter")
    fields = page.get_by_label("Set fields", exact=True)
    expect(fields).to_have_value(re.compile(r'"large":\s*9007199254740993'))
    expect(fields).to_have_value(re.compile(r'"decimal":\s*1\.0'))
    node(page, "step-1").press("Enter")
    literal = page.get_by_label("Compare with (JSON)", exact=True)
    literal.fill("1.0")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("exact integer")
    assert call(base, f"/api/workflows/{identity}", token=operator)["revision"] == 1
    literal.fill("1")

    first = None
    for raw, branch in (("1", "true"), ("1.0", "false"), ("1e0", "false")):
        run_id = trigger(page, raw)
        if first is None:
            first = run_id
        run = outcome(page, base, operator, run_id, 1, branch)
        assert isinstance(run["input"]["value"], float) is (branch == "false")
    literal.fill("2")
    updated, payload = save(page)
    assert updated["revision"] == 2 and '"decimal":1.0' in payload and '"large":9007199254740993' in payload
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    page.get_by_role("button", name=f"#{first} · succeeded", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{first} · succeeded")
    with page.expect_response(lambda response: response.url.endswith(f"/api/runs/{first}/replay")) as response:
        page.get_by_role("button", name="Replay pinned revision", exact=True).press("Enter")
    replay = response.value.json()["run_id"]
    expect(page.locator("#run-state")).to_have_text(f"#{replay} · succeeded")
    assert outcome(page, base, operator, replay, 1, "true")["replay_of"] == first
    assert errors == []


def main():
    with TemporaryDirectory(prefix="reddington-studio-conditions-") as directory, patch.dict(os.environ), sync_playwright() as app:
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
        print(json.dumps({"studio_workflow_conditions": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["keyboard_graph_editing", "typed_predicate_and_invalid_literal", "true_false_source_ports",
                                     "integer_decimal_exponent_request_bytes", "large_integer_edit_round_trip",
                                     "durable_branch_and_skipped_steps", "pinned_replay", "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
