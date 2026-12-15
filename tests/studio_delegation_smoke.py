"""Exercise local delegation from an authenticated Studio in Chromium."""

import argparse
from contextlib import closing
import json
import os
import re
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from delegation_api_smoke import confirm_parent
from identity_smoke import auth_file
from profile_inference_smoke import BRIDGE, peer_server
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]
WIDE_INTEGER = 9223372036854775806

HOLD_RECEIPT = """
(() => {
  const fetchNow = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await fetchNow(path, options);
    if (!window.holdReceipt || !/\\/delegations\\/\\d+$/.test(path)) return response;
    window.holdReceipt = false;
    const buffered = new Response(await response.text(), {
      status: response.status, headers: response.headers
    });
    await new Promise(resolve => {
      window.releaseReceipt = resolve;
      document.documentElement.dataset.receiptHeld = "true";
    });
    return buffered;
  };
})();
"""


def check_turn(page, key):
    page.get_by_label("Turn request key").fill(key)
    page.get_by_role("button", name="Check turn").press("Enter")


def run(page, base, tokens, width, screenshots):
    page.add_init_script(HOLD_RECEIPT)
    errors = []
    posts = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda request: posts.append(request.post_data_json)
            if request.method == "POST" and request.url.endswith("/delegations") else None)
    token = sign_in(page, base, tokens, "alpha")
    page.get_by_text("Local agent", exact=True).press("Enter")
    provider = page.get_by_label("Provider")
    provider.select_option("llama-local")
    page.get_by_label("Session", exact=True).fill("session")
    panel = page.get_by_role("region", name="Delegate a local task")
    expect(panel).to_be_hidden()
    page.get_by_label("Prompt", exact=True).fill("Synthetic parent")
    page.get_by_role("button", name="Send turn").press("Enter")
    expect(panel).to_be_visible()
    parent = page.get_by_label("Turn request key").input_value()
    assert parent

    argument = panel.get_by_label("Argument (JSON)")
    review = panel.get_by_role("button", name="Review delegation")
    approve = panel.get_by_role("button", name="Approve and run")
    preview = panel.get_by_label("Reviewed argument")
    result = panel.get_by_label("Delegation result")
    status = panel.get_by_role("status")
    events = panel.get_by_role("list", name="Delegation events")
    argument.fill("[1.5]")
    review.press("Enter")
    expect(status).to_contain_text("signed 64-bit integers")
    expect(approve).to_be_hidden()
    argument.fill("[2, 3]")
    review.press("Enter")
    expect(approve).to_be_focused()
    expect(preview).to_have_text("[2, 3]")
    argument.fill(f"[{WIDE_INTEGER}, 1]")
    expect(approve).to_be_hidden()
    review.press("Enter")
    expect(preview).to_have_text(f"[{WIDE_INTEGER}, 1]")
    expect(page.locator("#delegation-manifest")).to_have_text(re.compile(r"^[a-f0-9]{64}$"))
    assert not posts
    if screenshots:
        panel.screenshot(path=screenshots / f"delegation-review-{width}.png")
    approve.press("Enter")
    expect(result).to_have_text(str(WIDE_INTEGER + 1))
    expect(events.get_by_text("succeeded", exact=True)).to_be_visible()
    assert posts[0]["argument"] == [WIDE_INTEGER, 1] and posts[0]["approved"] is True
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        panel.screenshot(path=screenshots / f"delegation-result-{width}.png")

    # Let a real response arrive after the user changes to a different turn.
    page.evaluate("window.holdReceipt = true")
    panel.get_by_role("button", name="Refresh delegation").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-receipt-held", "true")
    confirm_parent(base, token, "second-parent")
    check_turn(page, "second-parent")
    expect(panel).to_be_visible()
    expect(result).to_be_hidden()
    page.evaluate("window.releaseReceipt()")
    expect(result).to_be_hidden()
    expect(page.locator("#delegation-events")).to_be_empty()

    panel.get_by_label("Tool to delegate").select_option("text.uppercase")
    argument.fill('"só cancelar"')
    review.press("Enter")
    approve.press("Enter")
    cancel = panel.get_by_role("button", name="Cancel delegation")
    expect(cancel).to_be_visible()
    cancel.press("Enter")
    expect(status).to_contain_text("cancelled")
    expect(events.get_by_text("user cancelled", exact=True)).to_be_visible()
    expect(result).to_be_hidden()
    assert len(posts) == 2

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    page.get_by_text("Local agent", exact=True).press("Enter")
    provider.select_option("llama-local")
    page.get_by_label("Session", exact=True).fill("session")
    with page.expect_response(lambda response: response.url.endswith(f"/model-turns/{parent}/delegations")) as receipt:
        check_turn(page, parent)
    assert receipt.value.status == 404
    expect(panel).to_be_hidden()
    assert str(WIDE_INTEGER + 1) not in page.locator("body").inner_text()
    assert not errors, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="reddington-studio-delegation-") as directory, patch.dict(os.environ), \
            sync_playwright() as api, peer_server() as (port, _, _):
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_LLAMA_PORT=str(port),
                          REDDINGTON_MODEL_BRIDGE=str(BRIDGE), REDDINGTON_MODEL_PROFILES="alpha")
        os.environ.pop("REDDINGTON_DELEGATION_PROFILES", None)
        browser = api.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        with launch(test_binary(), root / "disabled.sqlite", worker_mode="external") as base:
            page = browser.new_page()
            sign_in(page, base, tokens, "alpha")
            page.get_by_text("Local agent", exact=True).press("Enter")
            page.get_by_label("Provider").select_option("llama-local")
            page.get_by_label("Prompt", exact=True).fill("Synthetic parent")
            with page.expect_response(lambda response: response.url.endswith("/delegations")) as result:
                page.get_by_role("button", name="Send turn").press("Enter")
            assert result.value.status == 403
            expect(page.get_by_role("region", name="Delegate a local task")).to_be_hidden()
            page.context.close()
        os.environ["REDDINGTON_DELEGATION_PROFILES"] = "alpha"
        for width, height in VIEWPORTS:
            database = root / f"{width}.sqlite"
            with launch(test_binary(), database, worker_mode="external") as base:
                # Delay uppercase in the local queue to make the queued cancellation deterministic.
                with closing(sqlite3.connect(database)) as db, db:
                    db.execute("""CREATE TRIGGER hold_uppercase AFTER INSERT ON agent_delegations
                        WHEN NEW.tool = 'text.uppercase' BEGIN
                        UPDATE agent_delegations SET ready_ms = deadline_ms WHERE id = NEW.id;
                        END""")
                page = browser.new_page(viewport={"width": width, "height": height})
                run(page, base, tokens, width, args.screenshots)
                page.context.close()
        print(json.dumps({"chromium": browser.version, "viewports": VIEWPORTS, "model": "synthetic_loopback_parent",
                          "checks": ["opt_in", "keyboard", "review_invalidation", "exact_i64",
                                     "scoped_late_receipt", "queued_cancel", "reauthentication",
                                     "no_horizontal_overflow"]}))
        browser.close()


if __name__ == "__main__":
    main()
