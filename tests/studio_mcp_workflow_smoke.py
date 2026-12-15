"""Exercise the v2 MCP workflow review from the real Studio in Chromium."""

import argparse
import json
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from mcp_workflow_smoke import approve
from server_harness import launch, test_binary


def sign_in(page, base, tokens, account):
    page.goto(base)
    page.get_by_label("Operator or profile ID").fill(account)
    page.get_by_label("Access token").fill(tokens[account])
    with page.expect_response(lambda response: response.url.endswith("/api/session") and
                              response.request.method == "POST") as response:
        page.get_by_role("button", name="Sign in", exact=True).press("Enter")
    return response.value.json()["token"]


def exercise(page, base, tokens, required):
    failures = []
    posts = []
    page.on("pageerror", lambda error: failures.append(str(error)))

    def trace(request):
        if request.method == "POST" and request.url.endswith(("/mcp-approval", "/mcp-dispatch")):
            posts.append((request.url, request.post_data_json))

    page.on("request", trace)
    operator = sign_in(page, base, tokens, "operator")
    ready = call(base, "/api/mcp/workflow", token=operator)
    add = page.get_by_role("button", name="＋ MCP preview")
    panel = page.get_by_role("region", name="MCP step approval")
    if ready is None:
        expect(add).to_be_hidden()
        expect(panel).to_be_hidden()
        assert not required, "Bubblewrap fixture is required for real Studio acceptance"
        return False

    add.press("Enter")
    expect(add).to_be_disabled()
    expect(page.get_by_role("button", name="step-2 MCP preview")).to_be_visible()
    expect(page.get_by_label("Text to preview")).to_be_focused()
    page.get_by_label("Text to preview").fill("áβ💡ok")
    page.get_by_label("Characters to keep").fill("3")
    page.get_by_role("button", name="Run workflow").press("Enter")
    expect(panel).to_be_visible()
    expect(page.locator("#workflow-mcp-step")).to_contain_text("Revision 1")
    expect(page.locator("#events")).to_contain_text("step.approval_required")
    ready_run = re.search(r"#(\d+)", page.locator("#run-state").inner_text())[1]
    path = f"/api/runs/{ready_run}/steps/step-2/mcp-approval"

    # The draft advances to revision 2 while the run still owns revision 1.
    page.get_by_label("Text to preview").fill("new document arguments")
    page.get_by_role("button", name="Save revision").press("Enter")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    review = panel.get_by_role("button", name="Review pinned step")
    approve_step = panel.get_by_role("button", name="Approve workflow step")
    dispatch_step = panel.get_by_role("button", name="Dispatch approved step")
    status = page.locator("#workflow-mcp-status")
    review.press("Enter")
    expect(approve_step).to_be_enabled()
    assert json.loads(panel.get_by_label("Pinned MCP arguments").inner_text()) == {"text": "áβ💡ok", "limit": 3}
    assert not posts
    expect(dispatch_step).to_be_hidden()
    page.keyboard.press("Tab")
    expect(approve_step).to_be_focused()
    page.keyboard.press("Enter")
    expect(dispatch_step).to_be_enabled()
    expect(status).to_have_text("Step approved. Dispatch it when ready.")
    assert len(posts) == 1 and posts[0][1]["expected_generation"] == 0

    # An explicit replacement in the same authenticated login renders the visible grant stale.
    replace = approve(base, operator, path)["generation"]
    assert replace == 2
    dispatch_step.press("Enter")
    expect(status).to_have_text("MCP approval is inactive")
    expect(dispatch_step).to_be_hidden()
    assert not any(event["kind"] == "step.mcp_reserved"
                   for event in call(base, f"/api/runs/{ready_run}/events", token=operator))

    review.press("Enter")
    approve_step.press("Enter")
    expect(dispatch_step).to_be_enabled()
    captures = os.environ.get("REDDINGTON_TEST_SCREENSHOT_DIR")
    if captures:
        panel.screenshot(path=str(Path(captures) / f"mcp-review-{page.viewport_size['width']}.png"))
    dispatch_step.press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{ready_run} · succeeded")
    expect(page.locator("#result")).to_contain_text('"preview": "áβ💡"')
    expect(page.locator("#events")).to_contain_text("step.mcp_reserved · step-2 · #3 · operator")
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    page.get_by_role("button", name="Replay pinned revision").press("Enter")
    expect(panel).to_be_visible()
    expect(page.locator("#workflow-mcp-step")).to_contain_text("Revision 1")
    expect(dispatch_step).to_be_hidden()
    review.press("Enter")
    expect(approve_step).to_be_enabled()
    assert json.loads(panel.get_by_label("Pinned MCP arguments").inner_text())["text"] == "áβ💡ok"
    approve_step.press("Enter")
    expect(dispatch_step).to_be_enabled()
    dispatch_step.press("Enter")
    expect(page.locator("#run-state")).to_have_attribute("data-state", "succeeded")
    assert [int(post["expected_generation"]) for url, post in posts if url.endswith("/mcp-approval")] == [0, 2, 0]

    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#status")).to_have_text("Signed in to profile alpha.")
    expect(add).to_be_hidden()
    expect(panel).to_be_hidden()
    assert not failures, failures
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-sandbox", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-studio-workflow-") as tmp, patch.dict(os.environ), sync_playwright() as api:
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MCP_WORKFLOW="1", TMPDIR=str(root))
        browser = api.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"), args=["--no-sandbox"])
        results = []
        for width, height in ((1440, 900), (390, 844)):
            with launch(test_binary(), root / f"db-{width}.sqlite") as base:
                page = browser.new_page(viewport={"width": width, "height": height})
                results.append(exercise(page, base, tokens, args.require_sandbox))
                page.close()
        browser.close()
    assert all(results) or not any(results), "sandbox capability changed between viewports"
    message = ("desktop and smartphone, keyboard, pinned revision, stale approval and replay"
               if all(results) else "sandbox unavailable, controls hidden")
    print(f"Studio MCP workflow smoke passed — {message}.")


if __name__ == "__main__":
    main()
