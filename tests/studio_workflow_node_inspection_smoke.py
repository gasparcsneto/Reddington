"""Chromium checks for pinned read-only workflow checkpoints."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from test_workflow_switch_contract import fixture
from workflow_node_inspection_smoke import path, publish, start
from workflow_schedule_api_smoke import wait_run


def exercise(page, base, tokens, database, run, partial, finished):
    reads, errors = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda request: reads.append(request.url.removeprefix(base))
            if "/inspection" in request.url else None)
    sign_in(page, base, tokens, "operator")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    page.locator("#runs").get_by_role("button", name=f"#{run} · succeeded", exact=True).press("Enter")
    page.get_by_text("Inspect node checkpoints", exact=True).press("Enter")
    expect(page.locator("#inspection-publication")).to_have_text(f"Run #{run} · routing · Revision 1")
    node = page.locator("#inspection-node")
    status = page.locator("#inspection-status")
    checkpoint = page.get_by_label("Recorded checkpoint")
    inputs = page.get_by_role("list", name="Recorded inputs")
    assert not reads
    node.select_option("join")
    expect(status).to_contain_text("join · succeeded")
    expect(inputs).to_contain_text("staff · review / main · skipped · Decision gate")
    expect(inputs).to_contain_text("express · urgent / main · produced")
    expect(checkpoint).to_be_hidden()
    assert reads == [path(run, "join")]
    inputs.get_by_role("button", name="Read input express").press("Enter")
    expect(checkpoint).to_be_focused()
    expect(checkpoint).to_contain_text('"amount": 1.0')
    assert json.loads(checkpoint.text_content())["bucket"] == "urgent"
    page.get_by_role("button", name="Read output").press("Enter")
    expect(checkpoint).to_be_focused()
    assert reads == [path(run, "join"), path(run, "join") + "?payload=input&port=express",
                     path(run, "join") + "?payload=output"]
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")

    page.locator("#runs").get_by_role("button", name=f"#{partial} · partial to review · succeeded",
                                    exact=True).press("Enter")
    expect(checkpoint).to_be_hidden()
    expect(page.locator("#inspection-publication")).to_have_text(f"Run #{partial} · routing · Revision 1")
    page.get_by_text("Inspect node checkpoints", exact=True).press("Enter")
    expect(node.locator('option[value="urgent"]')).to_have_text("urgent · outside projection")
    node.select_option("urgent")
    expect(status).to_have_text("urgent · outside projection")
    node.select_option("review")
    expect(status).to_contain_text("review · skipped")
    expect(checkpoint).to_be_hidden()

    page.locator("#runs").get_by_role("button", name=f"#{run} · succeeded", exact=True).press("Enter")
    expect(page.locator("#inspection-publication")).to_have_text(f"Run #{run} · routing · Revision 1")
    page.get_by_text("Inspect node checkpoints", exact=True).press("Enter")
    node.select_option("gate")
    expect(status).to_contain_text("gate · succeeded")
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("UPDATE runs SET expired_ms=? WHERE id=?", (finished, run))
    page.get_by_role("button", name="Read output").press("Enter")
    expect(status).to_have_text("Run details have expired.")
    expect(checkpoint).to_be_hidden()
    assert not errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-inspection-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with sync_playwright() as api:
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            for width, height in ((1440, 900), (390, 844)):
                database = root / f"inspection-{width}.sqlite"
                with launch(test_binary(), database) as base:
                    operator = signin(base, "operator", tokens["operator"])
                    spec = fixture()
                    publish(base, operator, spec)
                    data = {"score": 95, "amount": 1.0}
                    run = start(base, operator, spec["id"], data)
                    finished = wait_run(base, operator, run)["finished_ms"]
                    partial = start(base, operator, spec["id"], data, target="review")
                    wait_run(base, operator, partial)
                    spec["nodes"][1]["routes"].reverse()
                    publish(base, operator, spec, 1)
                    page = browser.new_page(viewport={"width": width, "height": height})
                    exercise(page, base, tokens, database, run, partial, finished)
                    page.close()
            browser.close()
    print(json.dumps({"browser_viewports": [[1440, 900], [390, 844]], "pinned_revision": True,
                      "per_port_checkpoint": True, "exact_decimal": True, "expired": True}))


if __name__ == "__main__":
    main()
