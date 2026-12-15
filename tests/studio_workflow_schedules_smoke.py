"""Exercise workflow schedule management in the real Studio on loopback."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from workflow_schedule_api_smoke import ROOT, definition, draft, update
from workflow_schedule_runtime_smoke import OPT_IN, workflow

VIEWPORTS = [(1440, 900), (390, 844)]
FUTURE = 4_102_444_800_000
SCHEDULE = ROOT + "/daily"
DELAY = """
(() => {
  const real = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await real(path, options);
    const hold = window.holdSchedule && path.includes('/workflow-schedules/daily?') ? 'Read'
      : window.holdLogout && path === '/api/session' && options.method === 'DELETE' ? 'Logout' : null;
    if (!hold) return response;
    const saved = new Response(await response.text(), { status: response.status, headers: response.headers });
    await new Promise(resolve => {
      window['release' + hold] = resolve;
      document.documentElement.dataset['held' + hold] = 'true';
    });
    return saved;
  };
})();
"""


def seed_history(database):
    # A bounded fixture paginates history without waiting for 11 calendar occurrences.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        schedule, revision = db.execute(
            "SELECT id,revision FROM workflow_schedules WHERE schedule_key='daily'"
        ).fetchone()
        for index in range(11):
            first = FUTURE - (11 - index) * 60_000
            db.execute("INSERT INTO workflow_schedule_decisions VALUES(?,?,?,?,?,?,?,?)",
                       (schedule, revision, first, first, 1, 1, "skipped", first + 60_001))


def exercise(page, base, tokens, database):
    page.add_init_script(DELAY)
    errors, traffic = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda request: traffic.append((request.method, request.url)))
    panel = page.locator("#workflow-schedules")
    button = lambda label: panel.get_by_role("button", name=label, exact=True)
    heading = panel.locator("#schedule-heading")
    status = panel.get_by_role("status")

    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#workspace")).to_be_visible()
    expect(panel).to_be_hidden()
    assert not any("/workflow-schedules?" in url for _, url in traffic)
    operator = sign_in(page, base, tokens, "operator")
    expect(panel).to_be_visible()
    call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": workflow(17)})
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": workflow(22), "expected_revision": 1})
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    for index in range(10):
        call(base, ROOT, token=operator, method="POST", status=201, payload=draft(f"ref-{index:02}", FUTURE, 2))
    panel.get_by_text("Workflow schedules", exact=True).press("Enter")
    expect(button("ref-09 · Paused")).to_be_visible()
    button("New schedule").press("Enter")
    key = panel.get_by_label("Schedule key")
    expect(key).to_be_focused()
    key.fill("daily")
    expect(panel.get_by_label("Workflow ID")).to_have_value("scheduled")
    publication = panel.get_by_label("Published revision", exact=True)
    expect(publication).to_have_value("2")
    publication.fill("1")
    panel.get_by_label("Start date and time (UTC)").fill("2100-01-01T00:00:00.125")
    panel.get_by_label("Frequency").press("End")
    expect(panel.get_by_label("Frequency")).to_have_value("interval")
    panel.get_by_label("Interval (seconds)").fill("60.125")
    button("Create paused schedule").press("Enter")
    expect(heading).to_be_focused()
    expect(status).to_have_text("Paused schedule created.")
    created = call(base, SCHEDULE, token=operator)["schedule"]
    assert created["revision"] == 1 and not created["enabled"]
    assert created["definition"]["publication"] == 1
    assert created["definition"]["schedule"]["anchor_ms"] == FUTURE + 125
    assert created["definition"]["schedule"]["interval_ms"] == 60_125

    button("Next schedules").press("Enter")
    expect(button("ref-09 · Paused")).to_be_visible()
    button("Previous schedules").press("Enter")
    expect(button("daily · Paused")).to_be_visible()
    button("Review activation").press("Enter")
    expect(panel.locator("#schedule-review-heading")).to_be_focused()
    expect(panel.locator("#schedule-review-summary")).to_contain_text("scheduled · Published revision 1")
    assert call(base, SCHEDULE, token=operator)["schedule"]["revision"] == 1
    call(base, SCHEDULE + "/commands", token=operator, method="POST",
         payload=update(1, "replace", definition=definition(FUTURE + 125)))
    button("Enable schedule").press("Enter")
    expect(status).to_have_text("Schedule changed. Review its current settings before trying again.")
    expect(panel.locator("#schedule-meta")).to_have_text("Paused · Schedule revision 2")

    button("Edit schedule").press("Enter")
    expect(panel.get_by_label("Workflow ID")).to_be_focused()
    call(base, SCHEDULE + "/commands", token=operator, method="POST",
         payload=update(2, "replace", definition=definition(FUTURE + 250)))
    button("Refresh decisions").press("Enter")
    expect(panel.locator("#schedule-meta")).to_have_text("Paused · Schedule revision 3")
    button("Save schedule").press("Enter")
    expect(status).to_have_text("Schedule changed. Review its current settings before trying again.")
    assert call(base, SCHEDULE, token=operator)["schedule"]["definition"]["schedule"]["anchor_ms"] == FUTURE + 250

    button("Review activation").press("Enter")
    button("Enable schedule").press("Enter")
    expect(panel.locator("#schedule-meta")).to_have_text("Enabled · Schedule revision 4")
    button("Pause schedule").press("Enter")
    expect(panel.locator("#schedule-meta")).to_have_text("Paused · Schedule revision 5")
    button("Review publication revocation").press("Enter")
    expect(panel.locator("#schedule-review-summary")).to_contain_text("Revocation is permanent.")
    button("Cancel review").press("Enter")
    expect(button("Review publication revocation")).to_be_focused()
    assert not call(base, SCHEDULE, token=operator)["schedule"]["publication_revoked"]
    button("Review publication revocation").press("Enter")
    button("Revoke scheduled admission").press("Enter")
    expect(panel.locator("#schedule-meta")).to_have_text("Publication revoked · Schedule revision 5")
    expect(button("Review activation")).to_be_hidden()
    assert panel.evaluate("el => el.scrollWidth <= el.clientWidth + 1")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")

    seed_history(database)
    button("Refresh decisions").press("Enter")
    rows = panel.locator("#schedule-decisions li")
    expect(rows).to_have_count(10)
    expect(rows.first).to_contain_text("UTC")
    button("Next decisions").press("Enter")
    expect(rows).to_have_count(1)
    button("Previous decisions").press("Enter")
    expect(rows).to_have_count(10)

    page.evaluate("window.holdSchedule = window.holdLogout = true")
    button("Refresh decisions").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-read", "true")
    page.get_by_role("button", name="Sign out", exact=True).press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-logout", "true")
    page.evaluate("window.releaseRead()")
    expect(heading).to_be_empty()
    expect(rows).to_have_count(0)
    expect(panel).to_be_hidden()
    page.evaluate("window.releaseLogout()")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    assert errors == []


def main():
    with TemporaryDirectory(prefix="reddington-studio-schedules-") as directory, patch.dict(os.environ), sync_playwright() as app:
        path = Path(directory)
        authority = path / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for key in (OPT_IN, "REDDINGTON_ROUTINE_PROFILES"):
            os.environ.pop(key, None)
        chromium = app.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"), args=["--no-sandbox"],
        )
        for width, height in VIEWPORTS:
            database = path / f"{width}.sqlite"
            with launch(test_binary(), database) as base:
                page = chromium.new_page(viewport={"width": width, "height": height}, timezone_id="America/Sao_Paulo",
                                         is_mobile=width < 500, has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens, database)
                page.context.close()
        print(json.dumps({"studio_workflow_schedules": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["operator_scope", "keyboard", "utc_input", "publication_pin_review",
                                     "revision_conflict", "refresh_preserves_edit_revision", "enable_and_pause",
                                     "review_and_revoke", "catalog_and_history_pagination", "signout_clears_late_read",
                                     "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
