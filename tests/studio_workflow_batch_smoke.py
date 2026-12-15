"""Chromium acceptance for batch configuration, checkpoints and pinned replay."""

from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_conditions_smoke import node, save
from studio_workflow_join_smoke import source
from studio_workflow_wait_smoke import action_for_run

TITLE = "Batch progress workflow"
VIEWPORTS = [(1440, 900), (390, 844)]
RAW_INPUT = '{"payload":{"items":[1,1.0,false,null,{"id":"five"},[],6,7,8,9,10]}}'


def paused(database, enabled):
    with closing(sqlite3.connect(database)) as control, control:
        if enabled:
            control.execute("""
                CREATE TRIGGER studio_hold_batch BEFORE UPDATE OF state ON steps
                WHEN NEW.state='leased' AND EXISTS (
                    SELECT 1 FROM workflow_batches b
                    WHERE b.run_id=OLD.run_id AND b.node_id=OLD.node_id AND b.cursor=5
                )
                BEGIN SELECT RAISE(ABORT,'test pause after first batch'); END
            """)
        else:
            control.execute("DROP TRIGGER studio_hold_batch")


def create(page):
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill(TITLE)
    node(page, "result").press("Enter")
    page.get_by_role("button", name="Remove selected node", exact=True).press("Enter")
    page.get_by_role("button", name="＋ Batch items", exact=True).press("Enter")
    path = page.get_by_label("Items path (JSON list)", exact=True)
    size = page.get_by_label("Items per batch", exact=True)
    expect(path).to_be_focused()
    expect(path).to_have_value('["items"]')
    expect(size).to_have_value("5")
    path.fill("[]")
    page.get_by_role("button", name="Save revision", exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("1–16 JSON string keys")
    path.fill('["payload","items"]')
    for invalid in ("0", "65", "1.5", "1e1"):
        size.fill(invalid)
        page.get_by_role("button", name="Save revision", exact=True).press("Enter")
        expect(page.locator("#status")).to_contain_text("whole batch size")
    size.fill("5")
    page.get_by_role("button", name="＋ Set node", exact=True).press("Enter")
    page.get_by_label("Set fields", exact=True).fill('{"decimal":1.0,"large":9007199254740993}')
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth + 1")


def progress(page, identifier):
    expect(page.locator("#run-state")).to_have_text(f"#{identifier} · running")
    panel = page.locator("#run-batches")
    expect(panel).to_contain_text("step-1 · 5 of 11 items · working")
    bar = panel.get_by_role("progressbar", name="Items committed for step-1", exact=True)
    expect(bar).to_have_attribute("value", "5")
    expect(bar).to_have_attribute("max", "11")
    expect(page.locator("#events")).to_contain_text("step.batch_checkpoint · step-1 · Items 1–5")


def successful(page, base, operator, run):
    expect(page.locator("#run-state")).to_have_text(f"#{run} · succeeded")
    expect(page.locator("#run-batches")).to_contain_text("11 of 11 items · succeeded")
    events = page.locator("#events").get_by_text("step.batch_checkpoint · step-1", exact=False)
    expect(events).to_have_count(3)
    expect(events.nth(1)).to_contain_text("Items 6–10")
    expect(events.nth(2)).to_contain_text("Item 11")
    data = call(base, f"/api/runs/{run}", token=operator)
    assert data["revision"] == 1
    output = data["output"]["step-2"]
    assert output["item_count"] == 11 and [len(chunk) for chunk in output["batches"]] == [5, 5, 1]
    assert output["large"] == 9_007_199_254_740_993 and type(output["decimal"]) is float
    assert type(output["batches"][0][0]) is int and type(output["batches"][0][1]) is float
    assert sum(output["batches"], []) == json.loads(RAW_INPUT)["payload"]["items"]
    return data


def select_original(page, run):
    page.get_by_role("button", name=f"#{run} · succeeded", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{run} · succeeded")


def exercise(page, base, tokens, database):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    create(page)
    stored, payload = save(page)
    assert stored["revision"] == 1 and stored["workflow"]["schema_version"] == 6
    assert [edge["to_port"] for edge in stored["workflow"]["edges"]] == ["main", "main"]
    assert '"decimal":1.0' in payload and '"large":9007199254740993' in payload
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_have_text("Opened revision 1.")
    node(page, "step-1").press("Enter")
    expect(page.get_by_label("Items path (JSON list)", exact=True)).to_have_value('["payload","items"]')
    paused(database, True)
    page.get_by_role("textbox", name="JSON object", exact=True).fill(RAW_INPUT)
    queued, request = action_for_run(page, "Run workflow", "/api/runs")
    assert '1,1.0,false' in request
    original = queued["run_id"]
    progress(page, original)
    paused(database, False)
    assert successful(page, base, operator, original)["replay_of"] is None

    page.get_by_label("Items per batch", exact=True).fill("2")
    updated, _ = save(page)
    assert updated["revision"] == 2
    select_original(page, original)
    replayed, _ = action_for_run(page, "Replay pinned revision", f"/api/runs/{original}/replay")
    assert successful(page, base, operator, replayed["run_id"])["replay_of"] == original

    paused(database, True)
    select_original(page, original)
    replayed, _ = action_for_run(page, "Replay pinned revision", f"/api/runs/{original}/replay")
    cancelled = replayed["run_id"]
    progress(page, cancelled)
    page.get_by_role("button", name="Cancel run", exact=True).press("Enter")
    expect(page.locator("#run-state")).to_have_text(f"#{cancelled} · cancelled")
    expect(page.locator("#run-batches")).to_contain_text("5 of 11 items · cancelled")
    paused(database, False)
    assert errors == []


def old_browser(chromium, base, tokens):
    page = chromium.new_page()
    page.add_init_script("Object.defineProperty(JSON, 'rawJSON', { value: undefined })")
    sign_in(page, base, tokens, "operator")
    expect(page.get_by_label("Workflow name", exact=True)).to_have_value("New workflow")
    page.get_by_role("button", name=TITLE, exact=True).press("Enter")
    expect(page.locator("#status")).to_contain_text("workflows with batches in browsers without exact JSON number support")
    page.context.close()


def upgrade(chromium, base, tokens):
    page = chromium.new_page()
    operator = sign_in(page, base, tokens, "operator")
    page.get_by_role("button", name="New workflow", exact=True).press("Enter")
    page.get_by_label("Workflow name", exact=True).fill("Batch upgrade")
    page.get_by_role("button", name="＋ Join branches", exact=True).press("Enter")
    source(page, 2).select_option("trigger:main")
    older, _ = save(page)
    assert older["revision"] == 1 and older["workflow"]["schema_version"] == 5
    page.get_by_role("button", name="＋ Batch items", exact=True).press("Enter")
    page.get_by_label("Items path (JSON list)", exact=True).fill('["inputs"]')
    page.get_by_role("button", name="＋ Join branches", exact=True).press("Enter")
    source(page, 2).select_option("trigger:main")
    changed, _ = save(page)
    assert changed["revision"] == 2 and changed["workflow"]["schema_version"] == 6
    assert all("to_port" in edge for edge in changed["workflow"]["edges"])
    identifier = older["workflow"]["id"]
    original = call(base, f"/api/workflows/{identifier}?revision=1", token=operator)
    assert original["workflow"] == older["workflow"]
    page.context.close()


def main():
    with TemporaryDirectory(prefix="reddington-studio-batch-") as directory, patch.dict(os.environ), sync_playwright() as app:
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
        print(json.dumps({"studio_workflow_batch": "passed", "chromium": chromium.version, "viewports": VIEWPORTS}))
        chromium.close()


if __name__ == "__main__":
    main()
