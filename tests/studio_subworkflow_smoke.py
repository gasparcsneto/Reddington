"""Chromium acceptance for pinned subworkflows and related run navigation."""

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
from studio_workflow_conditions_smoke import node, save
from studio_workflow_wait_smoke import action_for_run
from workflow_call_smoke import child

TITLE = "Studio subworkflow"
VIEWPORTS = [(1440, 900), (390, 844)]


def hold_children(database, enabled):
    with closing(sqlite3.connect(database)) as fixture, fixture:
        if enabled:
            fixture.execute("""
                CREATE TRIGGER studio_pause_child BEFORE UPDATE OF state ON steps
                WHEN NEW.state='leased' AND EXISTS (
                    SELECT 1 FROM workflow_call_members m WHERE m.run_id=NEW.run_id AND m.depth>0
                )
                BEGIN SELECT RAISE(ABORT,'pause a managed child'); END
            """)
        else:
            fixture.execute("DROP TRIGGER studio_pause_child")


def show_run(page, run, state):
    expect(page.locator("#run-state")).to_have_text(f"#{run} · {state}")


def run_focused(page):
    return page.get_by_role("heading", name="Related runs", exact=True)


def verify(page, base, operator, run, value=314, number=1):
    show_run(page, run, "succeeded")
    view = call(base, f"/api/runs/{run}", token=operator)
    assert view["revision"] == number
    nested = next(step["child_run"] for step in view["steps"] if step["node_id"] == "step-1")
    expected = {"typed": 1.0, "value": value}
    assert view["output"]["step-1"] == {"outputs": {"leaf": expected}}
    assert type(view["output"]["step-1"]["outputs"]["leaf"]["typed"]) is float
    expect(page.locator("#events")).to_contain_text(f"step.child_admitted · step-1 · Child run #{nested}")
    expect(page.locator("#events")).to_contain_text(f"step.child_resumed · step-1 · Child run #{nested}")
    return nested


def open_child(page, root, nested, state):
    page.get_by_role("button", name=f"Open child run #{nested}", exact=True).press("Enter")
    show_run(page, nested, state)
    expect(run_focused(page)).to_be_focused()
    expect(page.get_by_role("button", name="Cancel run", exact=True)).to_be_hidden()
    expect(page.get_by_role("button", name="Replay pinned revision", exact=True)).to_be_hidden()
    page.get_by_role("button", name=f"Open parent run #{root}", exact=True).press("Enter")
    expect(run_focused(page)).to_be_focused()


def exercise(page, base, tokens, database):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    initial = signin(base, "operator", tokens["operator"])
    call(base, "/api/workflows", token=initial, method="POST", status=201, payload={"workflow": child(314)})
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill(TITLE)
    node(page, "result").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Subworkflow", exact=True).press("Enter")
    target = page.get_by_role("combobox", name="Target workflow", exact=True)
    expect(target).to_be_focused()
    expect(target).to_have_value("child")
    revision = page.get_by_label("Target revision", exact=True)
    expect(revision).to_have_value("1")
    revision.fill("0")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("positive revision")
    revision.fill("999")
    with page.expect_response(lambda response: response.url.endswith("/api/workflows/child?revision=999")) as response:
        page.get_by_role("button", name="Review target revision", exact=True).press("Enter")
    assert response.value.status == 404
    revision.fill("1")
    page.get_by_role("button", name="Review target revision", exact=True).press("Enter")
    expect(page.locator("#call-review-result")).to_have_text("Pure child · child · Revision 1 · IR v5")
    published, _ = save(page)
    document = published["workflow"]
    assert published["revision"] == 1 and document["schema_version"] == 7
    assert (document["nodes"][1]["workflow_id"], document["nodes"][1]["revision"]) == ("child", 1)
    assert document["edges"][0]["to_port"] == "main"
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")

    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    node(page, "step-1").press("Enter")
    expect(revision).to_have_value("1")
    page.get_by_role("textbox", name="JSON object", exact=True).fill('{"typed":1e0}')
    queued, request = action_for_run(page, "Run workflow", "/api/runs")
    assert '"typed":1e0' in request
    root = queued["run_id"]
    nested = verify(page, base, operator, root)
    open_child(page, root, nested, "succeeded")
    show_run(page, root, "succeeded")

    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": child(999), "expected_revision": 1})
    revision.fill("2")
    page.get_by_role("button", name="Review target revision", exact=True).press("Enter")
    expect(page.locator("#call-review-result")).to_have_text("Pure child · child · Revision 2 · IR v5")
    modified, _ = save(page)
    assert modified["revision"] == 2
    replayed, _ = action_for_run(page, "Replay pinned revision", f"/api/runs/{root}/replay")
    assert verify(page, base, operator, replayed["run_id"]) != nested

    hold_children(database, True)
    queued, _ = action_for_run(page, "Run workflow", "/api/runs")
    cancelled = queued["run_id"]
    show_run(page, cancelled, "running")
    expect(page.locator("#run-relations")).to_contain_text("step-1 · awaiting child")
    view = call(base, f"/api/runs/{cancelled}", token=operator)
    child_to_cancel = next(step["child_run"] for step in view["steps"] if step["node_id"] == "step-1")
    open_child(page, cancelled, child_to_cancel, "queued")
    show_run(page, cancelled, "running")
    page.get_by_role("button", name="Cancel run", exact=True).press("Enter")
    show_run(page, cancelled, "cancelled")
    open_child(page, cancelled, child_to_cancel, "cancelled")
    hold_children(database, False)
    assert errors == []


def old_browser(chromium, base, tokens):
    page = chromium.new_page()
    page.add_init_script("Object.defineProperty(JSON, 'rawJSON', { value: undefined })")
    sign_in(page, base, tokens, "operator")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("New workflow")
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("subworkflow calls in browsers without exact JSON number support")
    page.context.close()


def upgrade(chromium, base, tokens):
    page = chromium.new_page()
    operator = sign_in(page, base, tokens, "operator")
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill("Subworkflow upgrade")
    page.get_by_role("button", name="＋ Batch items", exact=True).press("Enter")
    older, _ = save(page)
    assert older["workflow"]["schema_version"] == 6 and older["revision"] == 1
    page.get_by_role("button", name="＋ Subworkflow", exact=True).press("Enter")
    page.get_by_role("combobox", name="Target workflow", exact=True).select_option("child")
    page.get_by_role("button", name="＋ Batch items", exact=True).press("Enter")
    changed, _ = save(page)
    assert changed["workflow"]["schema_version"] == 7 and changed["revision"] == 2
    identifier = older["workflow"]["id"]
    archived = call(base, f"/api/workflows/{identifier}?revision=1", token=operator)
    assert archived["workflow"] == older["workflow"]
    page.context.close()


def main():
    with TemporaryDirectory(prefix="reddington-studio-call-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for key in ("REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_WORKFLOW_SCHEDULER", "REDDINGTON_WORKFLOW_WEBHOOKS"):
            os.environ.pop(key, None)
        chromium = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                       args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            database = root / f"{width}.sqlite"
            with launch(test_binary(), database, stderr=subprocess.DEVNULL) as base:
                page = chromium.new_page(viewport={"width": width, "height": height}, is_mobile=width < 500,
                                         has_touch=width < 500)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens, database)
                page.context.close()
                if width == 1440:
                    old_browser(chromium, base, tokens)
                    upgrade(chromium, base, tokens)
        print(json.dumps({"studio_subworkflow": "passed", "chromium": chromium.version, "viewports": VIEWPORTS}))
        chromium.close()


if __name__ == "__main__":
    main()
