"""Validate local delivery grants and the inbox in Chromium over authenticated loopback."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import call, signin
from profile_goals_api_smoke import fixture
from profile_routine_delivery_api_smoke import change
from profile_routines_api_smoke import ANCHOR, PERIOD, draft
from profile_routines_supervisor_smoke import OPT_IN, ROOT
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]
PRIVATE = "private-work"
ALPHA_TITLE = "Review daily work"
DELAY = """
(() => {
  const next = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await next(path, options);
    const kind = window.inboxReadDelay && path.includes("/routines/inbox?")
      ? "Read" : window.inboxLogoutDelay && path === "/api/session" && options.method === "DELETE" ? "Logout"
      : window.inboxListDelay && path.includes("/beta/routines/schedules?") ? "List" : null;
    if (kind === null) return response;
    const saved = new Response(await response.text(), {status: response.status, headers: response.headers});
    await new Promise(resolve => {
      window["releaseInbox" + kind] = resolve;
      document.documentElement.dataset["heldInbox" + kind] = "true";
    });
    return saved;
  };
})();
"""


def create(base, profile, token, key, title):
    path = ROOT.format(profile=profile)
    call(base, path, token=token, method="POST", status=201, payload=draft(key, title))
    call(base, f"{path}/{key}/commands", token=token, method="POST",
         payload={"expected_revision": 1, "change": {"command": "enable"}})


def seed_inbox(database):
    # Preserve cohort size for paging while exercising real HTTP reads and writes.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        for profile, key, generation, items in (
            ("alpha", PRIVATE, 3, 11), ("beta", "beta-review", 1, 1),
        ):
            routine = db.execute("SELECT id FROM profile_routines WHERE profile=? AND routine_key=?",
                                 (profile, key)).fetchone()[0]
            found = db.execute("SELECT generation FROM profile_routine_delivery_grants WHERE routine=? AND revoked_ms IS NULL",
                               (routine,)).fetchone()[0]
            assert found == generation
            for index in range(items):
                due = ANCHOR + PERIOD * index
                db.execute("""
                    INSERT INTO profile_routine_occurrences(routine,scheduled_ms,revision,kind,recorded_ms)
                    VALUES (?,?,2,'scheduled',?)
                """, (routine, due, due))
                db.execute("""
                    INSERT INTO profile_routine_delivery_tickets(profile,routine,scheduled_ms,generation,state,decided_ms)
                    VALUES (?,?,?,?,'delivered',?)
                """, (profile, routine, due, generation, due + 20))
                db.execute("""
                    INSERT INTO profile_routine_inbox(profile,routine,scheduled_ms,published_ms) VALUES (?,?,?,?)
                """, (profile, routine, due, due + 20))


def exercise(page, base, tokens, width, screenshots, database):
    page.add_init_script(DELAY)
    errors = []
    writes = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def watch(request):
        if request.method == "POST" and request.url.endswith("/delivery"):
            writes.append(request.post_data_json)

    page.on("request", watch)
    sign_in(page, base, tokens, "operator")
    panel = page.locator("#profile-routines")
    expect(panel).to_be_hidden()
    alpha = sign_in(page, base, tokens, "alpha")
    colleague = signin(base, "colleague", tokens["colleague"])
    beta = signin(base, "beta", tokens["beta"])
    create(base, "alpha", alpha, PRIVATE, ALPHA_TITLE)
    create(base, "beta", beta, "beta-review", "Beta review")
    change(base, beta, "beta", "beta-review", 0, "authorize", policy="on_time")

    button = lambda label: panel.get_by_role("button", name=label, exact=True)
    meta = panel.locator("#routine-delivery-meta")
    status = panel.get_by_role("status")
    panel.get_by_text("Routines", exact=True).press("Enter")
    button(f"{ALPHA_TITLE} · Enabled").press("Enter")
    expect(panel.locator("#routine-heading")).to_have_text(ALPHA_TITLE)
    summary = panel.locator("#routine-delivery > summary")
    expect(summary).to_be_visible()
    summary.press("Enter")
    expect(meta).to_have_text("Delivery off")
    policy = panel.get_by_label("Delivery policy", exact=True)
    policy.press("End")
    expect(policy).to_have_value("all_occurrences")
    button("Review delivery authorization").press("Enter")
    review = panel.get_by_role("region", name="Confirm delivery authorization")
    expect(review.get_by_role("heading")).to_be_focused()
    expect(review).to_contain_text("Local inbox for this profile")
    expect(review).to_contain_text("Scheduled and recovered occurrences")
    assert not writes
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        review.screenshot(path=screenshots / f"delivery-review-{width}.png")
    button("Back to delivery").press("Enter")
    expect(review).to_be_hidden()
    expect(button("Review delivery authorization")).to_be_focused()
    assert not writes
    button("Review delivery authorization").press("Enter")
    button("Authorize delivery").press("Enter")
    expect(meta).to_have_text("Authorized · Generation 1 · Scheduled and recovered occurrences")
    expect(meta).to_be_focused()
    assert writes[-1] == {"expected_generation": 0, "change": {"command": "authorize", "policy": "all_occurrences"}}

    change(base, colleague, "alpha", PRIVATE, 1, "revoke")
    change(base, colleague, "alpha", PRIVATE, 1, "authorize", policy="on_time")
    button("Revoke delivery").press("Enter")
    expect(status).to_have_text("Delivery authorization changed. Review the latest generation before trying again.")
    expect(meta).to_have_text("Authorized · Generation 2 · Scheduled occurrences")
    assert writes[-1] == {"expected_generation": 1, "change": {"command": "revoke"}}
    button("Revoke delivery").press("Enter")
    expect(meta).to_have_text("Revoked · Generation 2")
    assert writes[-1] == {"expected_generation": 2, "change": {"command": "revoke"}}
    policy.press("Home")
    button("Review delivery authorization").press("Enter")
    expect(review).to_contain_text("Scheduled occurrences")
    button("Authorize delivery").press("Enter")
    expect(meta).to_have_text("Authorized · Generation 3 · Scheduled occurrences")
    assert writes[-1] == {"expected_generation": 2, "change": {"command": "authorize", "policy": "on_time"}}

    seed_inbox(database)
    panel.get_by_text("Local routine inbox", exact=True).press("Enter")
    inbox = panel.get_by_role("list", name="Routine inbox items")
    expect(inbox.get_by_role("listitem")).to_have_count(10)
    expect(inbox).to_contain_text(PRIVATE)
    expect(inbox).to_contain_text("Published 2100-01-01 00:00:00.020 UTC")
    assert "beta-review" not in inbox.text_content()
    button("Next inbox page").press("Enter")
    expect(inbox.get_by_role("listitem")).to_have_count(1)
    expect(inbox).to_contain_text("Scheduled 2100-01-01 00:10:00 UTC")
    expect(inbox).to_be_focused()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        panel.locator("#routine-inbox").screenshot(path=screenshots / f"delivery-inbox-{width}.png")
    button("Previous inbox page").press("Enter")
    expect(inbox.get_by_role("listitem")).to_have_count(10)

    page.evaluate("window.inboxReadDelay = window.inboxLogoutDelay = true")
    button("Refresh inbox").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-inbox-read", "true")
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-inbox-logout", "true")
    page.evaluate("async () => { window.releaseInboxRead(); await new Promise(resolve => setTimeout(resolve, 0)) }")
    expect(panel).to_be_hidden()
    assert PRIVATE not in panel.text_content()
    page.evaluate("window.releaseInboxLogout()")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "beta")
    page.evaluate("window.inboxListDelay = true")
    panel.get_by_text("Routines", exact=True).press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-inbox-list", "true")
    panel.get_by_text("Local routine inbox", exact=True).press("Enter")
    page.evaluate("window.releaseInboxList()")
    expect(inbox.get_by_role("listitem")).to_have_count(1)
    expect(inbox).to_contain_text("beta-review")
    assert PRIVATE not in panel.text_content()
    assert not errors, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="reddington-studio-delivery-") as directory, patch.dict(os.environ), sync_playwright() as api:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = fixture(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        os.environ.pop(OPT_IN, None)
        chromium = api.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            database = root / f"{width}.sqlite"
            with launch(test_binary(), database, worker_mode="external") as base:
                page = chromium.new_page(viewport={"width": width, "height": height}, timezone_id="America/Sao_Paulo")
                page.set_default_timeout(7000)
                exercise(page, base, tokens, width, args.screenshots, database)
                page.context.close()
        print(json.dumps({"studio_routine_delivery": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["profile_scope", "keyboard", "fixed_destination_review", "explicit_authorization",
                                     "stale_generation", "revocation_and_regrant", "local_inbox_pagination",
                                     "utc_timestamps", "overlapping_panel_reads", "late_response_on_signout", "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
