"""Chromium acceptance of explicit workflow run retention in Studio."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from workflow_run_retention_api_smoke import POLICY, age_run, publish, run

VIEWPORTS = [(1440, 900), (390, 844)]


def seed(base, database, tokens):
    operator = signin(base, "operator", tokens["operator"])
    publish(base, operator, "retention-fixture")
    publish(base, operator, "separate")
    for identifier, label in [("retention-fixture", "Reviewed history"), ("separate", "Other history")]:
        route = f"/api/workflows/{identifier}"
        current = call(base, route, token=operator)
        call(base, "/api/workflows", token=operator, method="POST", status=201,
             payload={"workflow": current["workflow"] | {"name": label}, "expected_revision": 1})
    removable, protected = run(base, operator), run(base, operator, "preserve")
    age_run(database, removable, protected)
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("""
            WITH RECURSIVE older(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM older WHERE i<16)
            INSERT INTO runs(workflow_id,revision,input,state,created_ms,finished_ms)
            SELECT 'retention-fixture',1,'{}','succeeded',1,10 FROM older
        """)
    return removable, protected


def exercise(page, base, database, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    removable, protected = seed(base, database, tokens)
    operator = sign_in(page, base, tokens, "operator")
    nav = page.get_by_role("navigation", name="Saved workflows")
    nav.get_by_role("button", name="Reviewed history", exact=True).press("Enter")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("Reviewed history")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    page.get_by_text("Run history retention", exact=True).press("Enter")
    mode = page.get_by_role("combobox", name="Retention policy", exact=True)
    expect(mode).to_have_value("disabled")
    preview = page.get_by_role("button", name="Preview eligible runs", exact=True)
    expect(preview).to_be_hidden()
    mode.select_option("after")
    page.get_by_role("textbox", name="Retention duration", exact=True).fill("1")
    page.get_by_role("combobox", name="Duration unit", exact=True).select_option("1000")
    page.get_by_role("button", name="Save retention policy", exact=True).press("Enter")
    status = page.locator("#retention-status")
    expect(status).to_have_text("Retention policy saved.")
    assert call(base, POLICY, token=operator)["age_ms"] == 1000
    confirm = page.get_by_role("button", name="Confirm run retention")
    heading = page.get_by_role("heading", name="Review eligible runs", exact=True)
    preview.press("Enter")
    expect(heading).to_be_focused()
    expect(page.locator("#retention-workflow")).to_have_text("retention-fixture")
    expect(page.locator("#retention-protected")).to_contain_text("1 protected")
    entries = page.get_by_role("list", name="Runs selected for retention").get_by_role("listitem")
    expect(entries).to_have_count(16)
    expect(entries.first).to_contain_text(f"#{removable} ")
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")
    page.get_by_role("button", name="Preview next page").press("Enter")
    expect(entries).to_have_count(1)
    page.get_by_role("button", name="Cancel retention review").press("Enter")
    expect(preview).to_be_focused()
    expect(confirm).to_be_hidden()
    assert call(base, f"/api/runs/{removable}", token=operator)["state"] == "succeeded"
    preview.press("Enter")
    expect(confirm).to_be_visible()
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("UPDATE workflow_run_retention_reviews SET expires_ms=0 WHERE actor='operator'")
    confirm.press("Enter")
    expect(status).to_contain_text("review is missing, expired or replaced")
    expect(confirm).to_be_hidden()
    preview.press("Enter")
    expect(confirm).to_be_visible()
    nav.get_by_role("button", name="Other history", exact=True).press("Enter")
    expect(mode).to_have_value("disabled")
    expect(confirm).to_be_hidden()
    nav.get_by_role("button", name="Reviewed history", exact=True).press("Enter")
    page.locator("#runs").get_by_role("button", name=f"#{removable} · succeeded", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{removable} · succeeded")
    preview.press("Enter")
    expect(confirm).to_be_visible()
    confirm.press("Enter")
    expect(status).to_have_text("Compacted details for 16 runs.")
    expect(page.locator("#run-state")).to_have_text("Ready")
    expect(page.locator("#runs").get_by_role("button", name=f"#{removable} · expired", exact=True)).to_be_disabled()
    expect(page.locator("#runs").get_by_role("button", name=f"#{protected} · succeeded", exact=True)).to_be_enabled()
    assert call(base, f"/api/runs/{removable}", token=operator, status=410)["error"] == "run_details_expired"
    assert call(base, f"/api/runs/{protected}", token=operator)["state"] == "succeeded"
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-retention-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            database = root / f"{width}.sqlite"
            with launch(test_binary(), database, stderr=subprocess.DEVNULL) as base:
                page = browser.new_page(viewport={"width": width, "height": height},
                                        is_mobile=width < 500, has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, database, tokens)
                page.context.close()
                page = browser.new_page(viewport={"width": width, "height": height})
                sign_in(page, base, tokens, "alpha")
                expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
                expect(page.get_by_text("Run history retention", exact=True)).to_be_hidden()
                page.context.close()
        print(json.dumps({"studio_run_retention": "passed", "chromium": browser.version,
                          "viewports": VIEWPORTS, "confirmation": "manual"}))
        browser.close()


if __name__ == "__main__":
    main()
