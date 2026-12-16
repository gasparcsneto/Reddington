"""Verify authoring, pure preview and execution of IR v8 transforms in Chromium."""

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
from studio_workflow_conditions_smoke import node, save
from studio_workflow_wait_smoke import action_for_run
from workflow_call_smoke import child


VIEWPORTS = [(1440, 900), (390, 844)]


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    fixture = signin(base, "operator", tokens["operator"])
    call(base, "/api/workflows", token=fixture, method="POST", status=201, payload={"workflow": child(314)})
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_role("textbox", name="Workflow name", exact=True).fill("Calculated totals")
    node(page, "result").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Transform", exact=True).press("Enter")
    assignments = page.get_by_role("textbox", name="Assignments (JSON)", exact=True)
    expect(assignments).to_be_focused()
    page.get_by_text("Add an assignment", exact=True).press("Enter")
    page.get_by_role("textbox", name="Output field", exact=True).fill("total")
    page.get_by_role("combobox", name="Expression operation", exact=True).select_option("add")
    page.get_by_role("textbox", name="Input path", exact=True).fill('["subtotal"]')
    page.get_by_role("textbox", name="Second JSON value", exact=True).fill("3")
    page.get_by_role("button", name="Insert assignment", exact=True).press("Enter")
    expect(assignments).to_be_focused()
    expressions = json.loads(assignments.input_value())
    assert expressions["total"] == {"op": "add", "left": {"op": "input", "path": [{"key": "subtotal"}]},
                                     "right": {"op": "literal", "value": 3}}
    expressions["copy"] = {"op": "input", "path": [{"key": "large"}]}
    expressions["typed"] = {"op": "input", "path": [{"key": "amount"}]}
    assignments.fill(json.dumps(expressions))
    request_input = page.get_by_role("textbox", name="JSON object", exact=True)
    button = page.get_by_role("button", name="Preview with run input", exact=True)
    request_input.fill('{"subtotal":"private fixture","large":9007199254740993,"amount":1e0}')
    button.press("Enter")
    expect(page.locator("#transform-preview-status")).to_have_text("An expression received a value of the wrong type.")
    expect(page.locator("#transform-preview-output")).to_be_hidden()
    request_input.fill('{"subtotal":2,"large":9007199254740993,"amount":1e0}')
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")
    with page.expect_response(lambda response: response.url.endswith("/api/workflow-expressions/preview")) as response:
        button.press("Enter")
    assert response.value.status == 200 and '"amount":1e0' in response.value.request.post_data
    expect(page.locator("#transform-preview-output")).to_be_visible()
    result = json.loads(page.locator("#transform-preview-output").text_content())
    assert result["total"] == 5 and result["copy"] == 9007199254740993
    assert type(result["typed"]) is float
    assert len(call(base, "/api/workflows", token=operator)) == 1
    assignments.fill(r'{"dup":{"op":"literal","value":1},"dup":{"op":"literal","value":2}}')
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Use unique JSON keys for transform assignments.")
    assert len(call(base, "/api/workflows", token=operator)) == 1
    assignments.fill(json.dumps(expressions))
    published, _ = save(page)
    assert published["workflow"]["schema_version"] == 8 and published["revision"] == 1
    queued, raw = action_for_run(page, "Run workflow", "/api/runs")
    assert '"amount":1e0' in raw
    expect(page.locator("#run-state")).to_have_text(f"#{queued['run_id']} · succeeded")
    view = call(base, f"/api/runs/{queued['run_id']}", token=operator)
    actual = view["output"]["step-1"]
    assert actual == result and type(actual["typed"]) is float
    page.get_by_role("button", name="＋ Subworkflow", exact=True).press("Enter")
    upgraded, _ = save(page)
    assert upgraded["workflow"]["schema_version"] == 8 and upgraded["revision"] == 2
    published_id = published["workflow"]["id"]
    old = call(base, f"/api/workflows/{published_id}?revision=1", token=operator)
    assert old["workflow"] == published["workflow"]
    page.get_by_role("navigation", name="Saved workflows").get_by_role("button", name="Calculated totals").press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 2.")
    node(page, "step-1").press("Enter")
    assert json.loads(assignments.input_value()) == expressions
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-expressions-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            with launch(test_binary(), root / f"{width}.sqlite", stderr=subprocess.DEVNULL) as base:
                page = browser.new_page(viewport={"width": width, "height": height},
                                        is_mobile=width < 500, has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens)
                page.context.close()
        print(json.dumps({"studio_workflow_expressions": "passed", "chromium": browser.version,
                          "viewports": VIEWPORTS, "ir_version": 8}))
        browser.close()


if __name__ == "__main__":
    main()
