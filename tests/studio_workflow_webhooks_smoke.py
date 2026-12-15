"""Chromium acceptance for local webhook provisioning and credential lifecycle."""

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
from workflow_schedule_api_smoke import wait_run
from workflow_schedule_runtime_smoke import workflow
from workflow_webhook_http_smoke import ADMIN, ENTRY, OPT_IN, command, delivery

VIEWPORTS = [(1440, 900), (390, 844)]
DELAY = """
(() => {
  const send = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await send(path, options);
    const label = window.holdRotation && path.endsWith('/commands') ? 'Rotation'
      : window.holdLogout && path === '/api/session' && options.method === 'DELETE' ? 'Logout' : null;
    if (!label) return response;
    const saved = new Response(await response.text(), {status: response.status, headers: response.headers});
    await new Promise(resolve => {
      window['release' + label] = resolve;
      document.documentElement.dataset['held' + label] = 'true';
    });
    return saved;
  };
})();
"""


def assert_absent(page, token):
    assert not page.evaluate("""token => document.documentElement.innerHTML.includes(token)
        || [...document.querySelectorAll('input')].some(input => input.value.includes(token))
        || JSON.stringify(localStorage).includes(token) || JSON.stringify(sessionStorage).includes(token)
        || document.cookie.includes(token) || location.href.includes(token)""", token)


def exercise(page, base, tokens):
    page.add_init_script(DELAY)
    errors, traffic = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda request: traffic.append(request.url))
    panel = page.locator("#workflow-webhooks")
    summary = panel.get_by_text("Workflow webhooks", exact=True)
    button = lambda label: panel.get_by_role("button", name=label, exact=True)
    status = panel.get_by_role("status")
    display = page.locator("#webhook-credential")
    heading = page.locator("#webhook-heading")
    profile = sign_in(page, base, tokens, "alpha")
    expect(page.locator("#workspace")).to_be_visible()
    expect(panel).to_be_hidden()
    assert not any("workflow-webhook" in url for url in traffic if "/api/" in url)
    call(base, "/api/workflow-webhook-mode", token=profile, status=403)
    call(base, ADMIN, token=profile, status=403)
    operator = sign_in(page, base, tokens, "operator")
    call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": workflow(11)})
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": workflow(22), "expected_revision": 1})
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    assert call(base, "/api/workflow-webhook-mode", token=operator) == {"enabled": True}
    for index in range(11):
        draft = {"endpoint": f"ref-{index:02}", "workflow_id": "scheduled", "publication": 2}
        call(base, ADMIN, token=operator, method="POST", status=201, payload=draft)
    for cursor in ("?limit=33", "?limit=0", "?after=a%20b", "?after=ref-01&after=ref-02"):
        call(base, ADMIN + cursor, token=operator, status=400)
    summary.press("Enter")
    expect(status).to_have_text("Local webhooks are enabled on this server.")
    expect(button("ref-09 · Paused")).to_be_visible()
    button("Next webhooks").press("Enter")
    expect(button("ref-10 · Paused")).to_be_visible()
    button("Previous webhooks").press("Enter")
    expect(button("ref-00 · Paused")).to_be_visible()

    button("New webhook").press("Enter")
    endpoint = panel.get_by_label("Endpoint name")
    expect(endpoint).to_be_focused()
    endpoint.fill("entry")
    expect(panel.get_by_label("Workflow ID")).to_have_value("scheduled")
    publication = panel.get_by_label("Published revision", exact=True)
    expect(publication).to_have_value("2")
    publication.fill("1")
    button("Create paused webhook").press("Enter")
    expect(status).to_have_text("Paused webhook created.")
    expect(panel.locator("#webhook-issued-heading")).to_be_focused()
    first = display.input_value()
    assert re.fullmatch(r"[A-Za-z0-9_-]{43}", first)
    expect(heading).to_have_text("entry")
    assert "credential" not in call(base, ENTRY, token=operator)
    assert all(set(item) == {"endpoint", "workflow_id", "publication", "generation", "state", "credential_configured"}
               for item in call(base, ADMIN, token=operator)["items"])
    assert panel.evaluate("el => el.scrollWidth <= el.clientWidth + 1")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")

    summary.press("Enter")
    expect(display).to_have_value("")
    assert_absent(page, first)
    summary.press("Enter")
    expect(button("entry · Paused")).to_be_visible()
    button("entry · Paused").press("Enter")
    expect(heading).to_be_focused()
    button("Review activation").press("Enter")
    expect(panel.locator("#webhook-review-summary")).to_contain_text("Published revision 1")
    externally_rotated = command(base, operator, 1, "rotate")["credential"]
    button("Enable webhook").press("Enter")
    expect(status).to_have_text("Webhook changed. Review its current settings before trying again.")
    expect(panel.locator("#webhook-meta")).to_have_text("Paused · Generation 2")
    expect(display).to_have_value("")
    button("Review activation").press("Enter")
    button("Enable webhook").press("Enter")
    expect(panel.locator("#webhook-meta")).to_have_text("Enabled · Generation 3")

    button("Review credential rotation").press("Enter")
    expect(panel.locator("#webhook-review-heading")).to_be_focused()
    button("Rotate credential").press("Enter")
    expect(status).to_have_text("Credential rotated.")
    issued = display.input_value()
    assert re.fullmatch(r"[A-Za-z0-9_-]{43}", issued) and issued != first and issued != externally_rotated
    button("Clear credential").press("Enter")
    expect(heading).to_be_focused()
    assert_absent(page, issued)
    delivery(base, externally_rotated, status=401)
    receipt = delivery(base, issued)
    run = wait_run(base, operator, receipt["run_id"])
    assert run["revision"] == 1 and run["output"]["result"]["value"] == 11

    button("Review revocation").press("Enter")
    expect(panel.locator("#webhook-review-summary")).to_contain_text("Revocation is permanent")
    button("Cancel review").press("Enter")
    expect(button("Review revocation")).to_be_focused()
    assert call(base, ENTRY, token=operator)["webhook"]["state"] == "enabled"
    button("Review revocation").press("Enter")
    button("Revoke webhook").press("Enter")
    expect(panel.locator("#webhook-meta")).to_have_text("Revoked · Generation 5")
    expect(button("Review credential rotation")).to_be_hidden()
    delivery(base, issued, status=401)

    button("ref-00 · Paused").press("Enter")
    expect(heading).to_have_text("ref-00")
    button("Review credential rotation").press("Enter")
    page.evaluate("window.holdRotation = window.holdLogout = true")
    button("Rotate credential").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-rotation", "true")
    page.get_by_role("button", name="Sign out", exact=True).press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-logout", "true")
    page.evaluate("async () => { window.releaseRotation(); await new Promise(resolve => setTimeout(resolve, 0)) }")
    expect(panel).to_be_hidden()
    expect(display).to_have_value("")
    expect(heading).to_be_empty()
    page.evaluate("window.releaseLogout()")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    assert errors == []


def main():
    with TemporaryDirectory(prefix="reddington-studio-webhooks-") as directory, patch.dict(os.environ), sync_playwright() as app:
        path = Path(directory)
        authority = path / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for key in (OPT_IN, "REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER"):
            os.environ.pop(key, None)
        chromium = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                       args=["--no-sandbox"])
        with launch(test_binary(), path / "disabled.sqlite") as base:
            page = chromium.new_page()
            operator = sign_in(page, base, tokens, "operator")
            assert call(base, "/api/workflow-webhook-mode", token=operator) == {"enabled": False}
            panel = page.locator("#workflow-webhooks")
            panel.get_by_text("Workflow webhooks", exact=True).press("Enter")
            expect(panel.get_by_role("status")).to_have_text("Local webhooks are disabled on this server.")
            expect(panel.get_by_role("button", name="New webhook")).to_be_hidden()
            page.context.close()
        os.environ[OPT_IN] = "local"
        for width, height in VIEWPORTS:
            with launch(test_binary(), path / f"{width}.sqlite") as base:
                page = chromium.new_page(viewport={"width": width, "height": height}, is_mobile=width < 500,
                                         has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens)
                page.context.close()
        print(json.dumps({"studio_workflow_webhooks": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["operator_scope_and_disabled_mode", "paged_catalog_without_secrets", "keyboard",
                                     "pinned_publication_review_and_run", "generation_conflict", "rotation_and_revocation",
                                     "credential_clear_and_no_browser_persistence", "late_credential_after_signout",
                                     "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
