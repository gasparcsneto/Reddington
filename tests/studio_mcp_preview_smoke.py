"""Exercise the authenticated Studio review and one-use MCP preview controls."""

import argparse
import json
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file
from mcp_approval_smoke import APPROVALS, SCHEMA, TOOL, test_bridge
from server_harness import launch, test_binary


def sign_in(page, base, tokens, account):
    page.goto(base)
    page.get_by_label("Operator or profile ID").fill(account)
    page.get_by_label("Access token").fill(tokens[account])
    page.get_by_role("button", name="Sign in", exact=True).click()


def review(panel, text, limit):
    panel.get_by_label("Preview text").fill(text)
    panel.get_by_label("Character limit").fill(str(limit))
    panel.get_by_role("button", name="Review arguments").click()
    expect(panel.locator("#mcp-preview-args")).to_be_visible()


def exercise(page, base, tokens, sandbox, check_expiry=False):
    page.clock.install()
    failures = []
    posts = []
    page.on("pageerror", lambda error: failures.append(str(error)))

    def trace(request):
        if request.method == "POST" and APPROVALS in request.url:
            posts.append((request.url, request.post_data_json))

    page.on("request", trace)
    sign_in(page, base, tokens, "operator")
    panel = page.locator("#mcp-preview")
    expect(panel).to_be_visible()
    panel.locator("summary").click()
    expect(panel.locator("#mcp-preview-tool")).to_have_text(TOOL)
    expect(panel.locator("#mcp-preview-schema")).to_have_text(SCHEMA)
    approve = panel.get_by_role("button", name="Approve fixture call")
    run = panel.get_by_role("button", name="Run approved fixture")
    status = panel.locator("#mcp-preview-status")

    review(panel, "áβ💡ok", 2)
    expect(approve).to_be_visible()
    assert not posts
    panel.get_by_label("Character limit").fill("3")
    expect(approve).to_be_hidden()
    panel.get_by_role("button", name="Review arguments").click()
    assert json.loads(panel.locator("#mcp-preview-args").inner_text()) == {"text": "áβ💡ok", "limit": 3}
    expect(run).to_be_hidden()
    approve.click()
    expect(status).to_have_text("Approved. Ready to run once.")
    expect(panel.locator("#mcp-preview-id")).to_have_text(re.compile(r"^[0-9a-f]{32}$"))
    expect(panel.locator("#mcp-preview-digest")).to_have_text(re.compile(r"^[0-9a-f]{64}$"))
    assert len(posts) == 1 and posts[0][0].endswith(APPROVALS)
    assert posts[0][1] == {"tool": TOOL, "schema_sha256": SCHEMA, "arguments": {"text": "áβ💡ok", "limit": 3}}
    expect(panel.get_by_label("Preview text")).to_be_disabled()
    panel.get_by_label("Preview text").evaluate("(input) => { input.value = 'changed after approval' }")
    run.click()
    expect(status).to_have_text("Fixture call confirmed.")
    expect(panel.locator("#mcp-preview-result")).to_contain_text("áβ💡")
    assert json.loads(panel.locator("#mcp-preview-result").inner_text()) == {"preview": "áβ💡", "truncated": True}
    expect(run).to_be_disabled()
    panel.get_by_role("button", name="Refresh receipt").click()
    expect(status).to_have_text("Fixture call confirmed.")
    assert len(posts) == 2 and posts[1][0].endswith("/invoke")
    assert posts[1][1] == {"text": "áβ💡ok", "limit": 3}
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    if check_expiry:
        panel.get_by_role("button", name="New review").click()
        review(panel, "expire this preview", 5)
        approve.click()
        expect(run).to_be_enabled()
        page.clock.fast_forward(120_050)
        expect(status).to_have_text("Approval expired.")
        expect(run).to_be_disabled()
        assert len(posts) == 3

    if sandbox and not check_expiry:
        panel.get_by_role("button", name="New review").click()
        review(panel, "reconciled preview", 4)
        approve.click()
        expect(run).to_be_enabled()
        endpoint = "**/api/mcp/pure/approvals/*/invoke"
        page.route(endpoint, lambda route: route.abort())
        run.click()
        expect(status).to_have_text("Invocation requested. Refresh the receipt to check its state.")
        expect(run).to_be_disabled()
        page.unroute(endpoint)
        panel.get_by_role("button", name="Refresh receipt").click()
        expect(run).to_be_enabled()
        run.click()
        expect(status).to_have_text("Fixture call confirmed.")
        expect(run).to_be_disabled()

    if not sandbox:
        panel.get_by_role("button", name="New review").click()
        review(panel, "fail preview", 3)
        approve.click()
        expect(run).to_be_enabled()
        run.click()
        expect(status).to_have_text("Fixture call failed. Approval consumed.")
        expect(panel.locator("#mcp-preview-result")).to_be_hidden()
        expect(run).to_be_disabled()

    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#status")).to_have_text("Signed in to profile alpha.")
    expect(panel).to_be_hidden()
    assert not failures, failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sandbox", action="store_true", help="Run the bundled Bubblewrap peer")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-studio-mcp-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        bridge = Path(__file__).resolve().parents[1] if args.sandbox else test_bridge(root / "bridge")
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MCP_PREVIEW_ROOT=str(bridge))
        with launch(test_binary(), root / "studio.sqlite") as base, sync_playwright() as api:
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            for width, height in ((1440, 900), (390, 844)):
                page = browser.new_page(viewport={"width": width, "height": height})
                exercise(page, base, tokens, args.sandbox, check_expiry=width == 390)
                page.close()
            browser.close()
    print("Studio MCP preview smoke passed: explicit review, single invocation, receipt state and operator scope.")


if __name__ == "__main__":
    main()
