"""Exercise profile routines in Chromium with Rust and SQLite over loopback."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from profile_routines_api_smoke import ROOT, draft
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]
PRIVATE = "Private archive schedule"
TITLE = "Review incoming work"
DETAIL = ROOT + "/daily"
ANCHOR = 4_102_444_800_250
INTERVAL = 60_125

DELAY = """
(() => {
  const next = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await next(path, options);
    const kind = window.routineReadDelay && path.includes("/routines/schedules/archive?")
      ? "Read" : window.routineLogoutDelay && path === "/api/session" && options.method === "DELETE" ? "Logout" : null;
    if (kind === null) return response;
    const saved = new Response(await response.text(), {status: response.status, headers: response.headers});
    await new Promise(resolve => {
      window["releaseRoutine" + kind] = resolve;
      document.documentElement.dataset["heldRoutine" + kind] = "true";
    });
    return saved;
  };
})();
"""


def seed_history(database):
    # Test pagination with independently sized collections.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        routine, revision, anchor, interval = db.execute(
            "SELECT id,revision,anchor_ms,interval_ms FROM profile_routines WHERE profile='alpha' AND routine_key='daily'"
        ).fetchone()
        assert (revision, anchor, interval) == (5, ANCHOR, INTERVAL)
        for index in range(12):
            due = anchor + index * interval
            missed = int(index == 10)
            kind = "skipped" if missed else "scheduled"
            recorded = due + (251 if missed else 0)
            db.execute("INSERT INTO profile_routine_decisions VALUES(?,?,?,?,?,?,?,?)",
                       (routine, revision, due, due, 1, missed, kind, recorded))
            if not missed:
                db.execute("INSERT INTO profile_routine_occurrences VALUES(?,?,?,?,?)",
                           (routine, due, revision, kind, recorded))
        db.execute("UPDATE profile_routines SET processed_through_ms=?,next_ms=? WHERE id=?",
                   (anchor + 11 * interval, anchor + 12 * interval, routine))


def exercise(page, base, tokens, width, screenshots, database):
    page.add_init_script(DELAY)
    errors = []
    requests = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def record(request):
        if request.method == "POST" and "/routines/schedules" in request.url:
            requests.append(request.post_data_json)

    page.on("request", record)
    sign_in(page, base, tokens, "operator")
    panel = page.locator("#profile-routines")
    expect(panel).to_be_hidden()
    alpha = sign_in(page, base, tokens, "alpha")
    call(base, ROOT, token=alpha, method="POST", status=201, payload=draft("archive", PRIVATE))
    for index in range(10):
        call(base, ROOT, token=alpha, method="POST", status=201,
             payload=draft(f"ref-{index:02}", f"Reference {index:02}"))
    button = lambda label: panel.get_by_role("button", name=label, exact=True)
    status = panel.get_by_role("status")
    heading = panel.locator("#routine-heading")
    meta = panel.locator("#routine-meta")

    panel.get_by_text("Routines", exact=True).press("Enter")
    expect(button(f"{PRIVATE} · Paused")).to_be_visible()
    button("Next routines").press("Enter")
    expect(button("Reference 09 · Paused")).to_be_visible()
    button("Previous routines").press("Enter")
    expect(button(f"{PRIVATE} · Paused")).to_be_visible()

    button("New routine").press("Enter")
    key = panel.get_by_label("Routine key", exact=True)
    expect(key).to_be_focused()
    key.fill("daily")
    panel.get_by_label("Routine title", exact=True).fill(TITLE)
    panel.get_by_label("Start date and time (UTC)", exact=True).fill("2100-01-01T00:00:00.25")
    frequency = panel.get_by_label("Frequency", exact=True)
    frequency.press("End")
    expect(frequency).to_have_value("interval")
    panel.get_by_label("Interval (seconds)", exact=True).fill("60.125")
    panel.get_by_label("Late tolerance (seconds)", exact=True).fill("0.25")
    policy = panel.get_by_label("Missed occurrence policy", exact=True)
    policy.press("End")
    expect(policy).to_have_value("coalesce_latest")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        panel.locator("#routine-form").screenshot(path=screenshots / f"routine-form-{width}.png")
    button("Create routine").press("Enter")
    expect(heading).to_have_text(TITLE)
    expect(heading).to_be_focused()
    expect(meta).to_have_text("Paused · Revision 1 · daily")
    assert requests[-1]["definition"]["schedule"] == {
        "anchor_ms": ANCHOR, "interval_ms": INTERVAL, "grace_ms": 250, "misfire": "coalesce_latest",
    }

    button("Enable routine").press("Enter")
    expect(meta).to_have_text("Enabled · Revision 2 · daily")
    expect(panel.locator("#routine-next-time time")).to_have_text("2100-01-01 00:00:00.250 UTC")
    call(base, DETAIL + "/commands", token=alpha, method="POST",
         payload={"expected_revision": 2, "change": {"command": "pause"}})
    button("Pause routine").press("Enter")
    expect(status).to_have_text("Routine changed. Review the latest revision before trying again.")
    expect(meta).to_have_text("Paused · Revision 3 · daily")

    button("Edit schedule").press("Enter")
    title = panel.get_by_label("Routine title", exact=True)
    expect(title).to_be_focused()
    expect(panel.get_by_label("Interval (seconds)", exact=True)).to_have_value("60.125")
    title.fill("Review incoming work <pending>")
    button("Save schedule").press("Enter")
    expect(heading).to_have_text("Review incoming work <pending>")
    expect(meta).to_have_text("Paused · Revision 4 · daily")
    button("Enable routine").press("Enter")
    expect(meta).to_have_text("Enabled · Revision 5 · daily")
    seed_history(database)
    button("Refresh routines").press("Enter")
    expect(panel.locator("#routine-next-time time")).to_have_text("2100-01-01 00:12:01.750 UTC")
    panel.get_by_text("Routine history", exact=True).press("Enter")
    records = panel.get_by_role("list", name="Routine records")
    expect(records.get_by_role("listitem")).to_have_count(10)
    button("Next records").press("Enter")
    expect(records.get_by_role("listitem")).to_have_count(2)
    expect(records).to_contain_text("Skipped · 1 considered, 1 missed")
    expect(records).to_be_focused()
    kind = panel.get_by_label("History type", exact=True)
    kind.select_option("occurrences")
    expect(records.get_by_role("listitem")).to_have_count(10)
    button("Next records").press("Enter")
    expect(records.get_by_role("listitem")).to_have_count(1)
    expect(records).to_contain_text("Scheduled 2100-01-01 00:11:01.625 UTC")
    kind.select_option("configurations")
    expect(records.get_by_role("listitem")).to_have_count(5)
    expect(records).to_contain_text("Revision 4 · Schedule edited")
    kind.select_option("decisions")
    expect(records.get_by_role("listitem")).to_have_count(2)
    button("Previous records").press("Enter")
    expect(records.get_by_role("listitem")).to_have_count(10)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        panel.locator("#routine-detail").screenshot(path=screenshots / f"routine-detail-{width}.png")

    button("Pause routine").press("Enter")
    expect(meta).to_have_text("Paused · Revision 6 · daily")
    expect(panel.locator("#routine-next-time")).to_have_text("—")
    assert requests[-1] == {"expected_revision": 5, "change": {"command": "pause"}}

    page.evaluate("window.routineReadDelay = window.routineLogoutDelay = true")
    button(f"{PRIVATE} · Paused").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-routine-read", "true")
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-routine-logout", "true")
    page.evaluate("async () => { window.releaseRoutineRead(); await new Promise(resolve => setTimeout(resolve, 0)) }")
    expect(panel).to_be_hidden()
    assert PRIVATE not in panel.text_content()
    page.evaluate("window.releaseRoutineLogout()")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "beta")
    panel.get_by_text("Routines", exact=True).press("Enter")
    expect(status).to_have_text("No routines on this page.")
    assert PRIVATE not in panel.text_content()
    assert not errors, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="reddington-studio-routines-") as directory, patch.dict(os.environ), sync_playwright() as api:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        os.environ.pop("REDDINGTON_ROUTINE_PROFILES", None)
        chromium = api.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            database = root / f"{width}.sqlite"
            with launch(test_binary(), database, worker_mode="external") as base:
                page = chromium.new_page(viewport={"width": width, "height": height}, timezone_id="America/Sao_Paulo")
                page.set_default_timeout(7000)
                exercise(page, base, tokens, width, args.screenshots, database)
                page.context.close()
        print(json.dumps({"studio_routines": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["profile_scope", "keyboard", "utc_milliseconds", "schedule_policy",
                                     "enable_pause_and_revision_conflict", "list_pagination",
                                     "independent_history_pagination", "late_response_on_signout",
                                     "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
