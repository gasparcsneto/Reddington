"""Playwright observations with synthetic data in the disposable Canvas instance."""

import argparse
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time

from playwright.sync_api import TimeoutError as PlaywrightTimeout
from playwright.sync_api import expect, sync_playwright

from fixtures import branch_loop, error_workflow, parent_workflow, scale, subworkflow
from lab import PORTS


def authenticate(context, service):
    password_file = Path(f"/tmp/reddington-c2-{service}-password")
    if service == "canvas" and not password_file.exists():
        previous_probe = Path("/tmp/reddington-c2-ui-password")
        if previous_probe.exists():
            password_file = previous_probe
    email = "c2-fixture@example.invalid"
    if password_file.exists():
        response = context.request.post("/rest/login", data={
            "emailOrLdapLoginId": email, "password": password_file.read_text(),
        })
    else:
        password = secrets.token_hex(14) + "a1Z!"
        response = context.request.post("/rest/owner/setup", data={
            "email": email, "firstName": "Audit", "lastName": "Fixture", "password": password,
        })
        if response.ok:
            password_file.write_text(password)
    if not response.ok:
        raise RuntimeError(f"Fixture authentication returned HTTP {response.status}")


def create(context, payload):
    response = context.request.post("/rest/workflows", data=payload)
    if not response.ok:
        raise RuntimeError(f"Workflow fixture returned HTTP {response.status}")
    return response.json()["data"]["id"]


def center(locator):
    box = locator.bounding_box()
    if box is None:
        raise AssertionError("Element is outside the rendered Canvas")
    return box["x"] + box["width"] / 2, box["y"] + box["height"] / 2


def drag(page, origin, destination):
    page.mouse.move(*origin)
    page.mouse.down()
    page.mouse.move(*destination, steps=14)
    page.mouse.up()


def open_canvas(page, workflow_id):
    page.goto(f"/workflow/{workflow_id}")
    expect(page.get_by_test_id("canvas-wrapper")).to_be_visible()


def editor_interaction(page, context):
    open_canvas(page, "new")
    page.get_by_test_id("node-creator-plus-button").click()
    search = page.get_by_test_id("node-creator-search-bar").locator("input").first
    if search.count() == 0:
        search = page.locator('input[data-test-id="node-creator-search-bar"]')
    search.fill("manual trigger")
    page.get_by_text(re.compile(r"^Trigger manually$|^Manual Trigger$")).last.click()
    page.keyboard.press("Escape")
    nodes = page.get_by_test_id("canvas-node")
    expect(nodes).to_have_count(1)
    start_point = center(nodes.first)
    drag(page, start_point, (start_point[0] - 140, start_point[1] - 75))
    after = center(nodes.first)
    movement = round(after[0] - start_point[0], 2)
    assert abs(movement) > 30

    page.get_by_test_id("node-creator-plus-button").click()
    search.fill("edit fields")
    page.get_by_text(re.compile(r"^Edit Fields \(Set\)$|^Edit Fields$")).last.click()
    page.keyboard.press("Escape")
    expect(nodes).to_have_count(2)
    fixture = scale(2)
    fixture["connections"] = {}
    open_canvas(page, create(context, fixture))
    origin = page.locator('[data-test-id="canvas-node"][data-node-name="Start"]')
    destination = page.locator('[data-test-id="canvas-node"][data-node-name="Step 001"]')
    output = origin.get_by_test_id("canvas-node-output-handle").first
    target = destination.get_by_test_id("canvas-node-input-handle").first
    wrong = destination.get_by_test_id("canvas-node-output-handle").first
    edges = page.get_by_test_id("edge")
    expect(edges).to_have_count(0)
    drag(page, center(output), center(wrong))
    page.keyboard.press("Escape")
    expect(edges).to_have_count(0)
    drag(page, center(output), center(target))
    expect(edges).to_have_count(1)
    return {"created": nodes.count(), "movement_css_px": movement, "connection_edges": edges.count(),
            "invalid_output_target_added_edges": 0, "explicit_valid_drag": True}


def run_workflow(page, cutoff=None):
    with page.expect_response(lambda response: response.request.method == "POST"
                              and "/run" in response.url, timeout=10000) as operation:
        if cutoff:
            node = page.locator(f'[data-test-id="canvas-node"][data-node-name="{cutoff}"]')
            node.hover()
            node.get_by_test_id("execute-node-button").click()
        else:
            page.get_by_test_id("execute-workflow-button").first.click()
    response = operation.value
    if not response.ok:
        raise RuntimeError(f"Editor execute returned HTTP {response.status}")
    body = response.json()["data"]
    execution_id = body.get("executionId") or body.get("id")
    assert execution_id, "Run returned no execution ID"
    execution = None
    for _ in range(40):
        fetched = page.request.get(f"/rest/executions/{execution_id}?unflattedResponse=true")
        if fetched.ok:
            execution = fetched.json()["data"]
            if execution.get("status") in {"success", "error", "crashed", "canceled"}:
                break
        page.wait_for_timeout(250)
    assert execution and execution.get("status") in {"success", "error"}, "Execution failed to settle"
    return execution, response.request.post_data_json


def results(execution):
    data = execution.get("data", {})
    if isinstance(data, str):
        flatted = os.environ.get(
            "REDDINGTON_FLATTED",
            "/tmp/reddington-upstream/n8n/node_modules/.pnpm/flatted@3.4.2/node_modules/flatted",
        )
        decoded = subprocess.run(
            ["node", "-e", 'const f=require(process.argv[1]); const s=require("node:fs").readFileSync(0,"utf8"); console.log(JSON.stringify(f.parse(s).resultData.runData));', flatted],
            input=data, text=True, capture_output=True, check=True, timeout=10,
        )
        return json.loads(decoded.stdout)
    return data.get("resultData", {}).get("runData", {})


def editor_execution(page, context):
    fixture = branch_loop()
    workflow_id = create(context, fixture)
    open_canvas(page, workflow_id)
    complete, _ = run_workflow(page)
    observed = results(complete)
    assert complete["status"] == "success"
    assert observed.get("Above") and observed.get("Below") and observed.get("Done"), list(observed)
    last = page.locator('[data-test-id="canvas-node"][data-node-name="Done"]')
    last.dblclick()
    expect(page.get_by_test_id("ndv-input-panel")).to_be_visible()
    expect(page.get_by_test_id("output-panel")).to_be_visible()
    output = page.get_by_test_id("output-panel").inner_text()
    assert "done" in output or "true" in output, "Result value missing from output panel"
    return {"mode":complete["mode"], "status":complete["status"],
            "above_runs":len(observed["Above"]), "below_runs":len(observed["Below"]),
            "loop_invocations":len(observed["Batches"]), "output_value_displayed":True,
            "input_output_panels":True}


def partial_and_history(page, context):
    workflow_id = create(context, scale(4))
    open_canvas(page, workflow_id)
    whole, _ = run_workflow(page)
    assert whole["status"] == "success"
    partial, request = run_workflow(page, cutoff="Step 002")
    selected = request.get("destinationNode") or request.get("triggerToStartFrom")
    assert selected and "Step 002" in str(selected)
    assert partial["status"] == "success"
    page.get_by_test_id("radio-button-executions").click()
    expect(page.get_by_text(re.compile("Succeeded|Success")).first).to_be_visible(timeout=10000)
    return {"integral": whole["status"], "partial": partial["status"],
            "partial_destination": "Step 002", "history_success_visible": True}


def error_and_subworkflow(page, context):
    error_id = create(context, error_workflow())
    open_canvas(page, error_id)
    execution, _ = run_workflow(page)
    assert execution["status"] == "error"
    expect(page.get_by_text("C2 synthetic failure", exact=False).first).to_be_visible(timeout=6000)
    child_id = create(context, subworkflow())
    parent_id = create(context, parent_workflow(child_id))
    open_canvas(page, parent_id)
    parent, _ = run_workflow(page)
    assert parent["status"] == "success"
    call = results(parent)["Call Child"][-1]["data"]["main"][0][0]["json"]
    assert call["child"] == 314
    return {"error_status":execution["status"], "error_visible":True, "child_output":314}


def import_export(page):
    open_canvas(page, "new")
    fixture = scale(10)
    page.get_by_test_id("workflow-import-input").set_input_files({
        "name":"c2-import.json", "mimeType":"application/json",
        "buffer":json.dumps(fixture).encode(),
    })
    skip = page.get_by_role("button", name="Skip", exact=True)
    try:
        skip.wait_for(state="visible", timeout=7500)
    except PlaywrightTimeout:
        pass
    else:
        skip.click()
    expect(page.get_by_test_id("canvas-node")).to_have_count(10)
    page.get_by_test_id("workflow-menu").click()
    with page.expect_download(timeout=8000) as handle:
        page.get_by_text("Export JSON", exact=True).click()
        try:
            skip.wait_for(state="visible", timeout=4500)
        except PlaywrightTimeout:
            pass
        else:
            skip.click()
    exported = json.loads(handle.value.path().read_text())
    assert len(exported["nodes"]) == 10
    assert len(exported["connections"]) == 9
    return {"imported_nodes":10,"exported_nodes":10,"exported_connections":9}


def scale_and_viewports(page, context):
    samples = []
    for total in (10, 100, 300):
        workflow_id = create(context, scale(total))
        for width, height in ((1440, 900), (1024, 768), (390, 844)):
            page.set_viewport_size({"width":width,"height":height})
            start = time.perf_counter()
            open_canvas(page, workflow_id)
            expect(page.get_by_test_id("canvas-node")).to_have_count(total, timeout=20000)
            elapsed = round((time.perf_counter() - start) * 1000)
            canvas = page.get_by_test_id("canvas-wrapper").bounding_box()
            fit = page.get_by_test_id("zoom-to-fit")
            usable = fit.is_visible() and canvas["width"] > 0
            if usable:
                fit.click()
            samples.append({"nodes":total,"viewport":[width,height],"load_ms":elapsed,
                            "canvas_width":round(canvas["width"]),"fit_control_usable":usable})
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", nargs="*")
    cases = parser.parse_args().cases
    os.umask(0o077)
    with sync_playwright() as browser_api:
        browser_api.selectors.set_test_id_attribute("data-test-id")
        browser = browser_api.chromium.launch(executable_path="/usr/bin/chromium",
                                              args=["--no-sandbox"])
        context = browser.new_context(base_url=f"http://127.0.0.1:{PORTS['canvas']}",
                                      viewport={"width":1440,"height":900})
        authenticate(context, "canvas")
        scenarios = {
            "canvas_edit": lambda p: editor_interaction(p, context),
            "branch_loop_data": lambda p: editor_execution(p, context),
            "partial_history": lambda p: partial_and_history(p, context),
            "error_subworkflow": lambda p: error_and_subworkflow(p, context),
            "import_export": import_export,
            "sizes": lambda p: scale_and_viewports(p, context),
        }
        report_file = Path("/tmp/reddington-c2-canvas-results.json")
        report = json.loads(report_file.read_text()) if cases and report_file.exists() else {}
        for name, test in scenarios.items():
            if cases and name not in cases:
                continue
            page = context.new_page()
            page.set_default_timeout(6000)
            try:
                report[name] = {"status":"passed","data":test(page)}
            except Exception as error:
                report[name] = {"status":"failed","error":str(error)[:650]}
                path = Path(tempfile.gettempdir()) / f"reddington-c2-{name}.png"
                page.screenshot(path=path)
            print(json.dumps({name:report[name]}, ensure_ascii=False), flush=True)
            page.close()
        browser.close()
        report_file.write_text(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
