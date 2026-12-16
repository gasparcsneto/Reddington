"""Follow one workflow through comparison, restore, publication and restart."""

from hashlib import sha256
import json
import os
from pathlib import Path
from secrets import token_hex
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from studio_workflow_revision_comparison_smoke import VIEWPORTS, publish
from studio_workflow_partial_execution_smoke import select_target, submit
from workflow_draft_api_smoke import save
from workflow_partial_execution_smoke import document
from workflow_schedule_api_smoke import wait_run

PATH = "/api/workflows/partial-fixture"


def lifecycle_workflow(value, name):
    workflow = document(value) | {"name": name}
    terminal = next(node for node in workflow["nodes"] if node["id"] == "descendant")
    terminal["fields"] = {"terminal": True}
    return workflow


def stage(page, base, tokens):
    reviewer = signin(base, "reviewer", tokens["reviewer"])
    prior = lifecycle_workflow(10, "Historical source")
    current = lifecycle_workflow(20, "Active before restore")
    original_draft = lifecycle_workflow(30, "Saved operator draft")
    publish(base, reviewer, prior)
    publish(base, reviewer, current, expected=1)
    save(base, reviewer, original_draft, revision=2)
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    expect(page.get_by_label("Workflow name")).to_have_value(current["name"])
    select_target(page, "selected")
    page.get_by_role("textbox", name="JSON object", exact=True).fill('{"enabled":true}')
    admitted, raw = submit(page)
    assert json.loads(raw)["target"] == "selected"
    partial = wait_run(base, operator, admitted["run_id"])
    assert partial["revision"] == 2
    assert partial["output"] == {"selected": {"enabled": True, "value": 20}}

    page.get_by_text("Saved drafts", exact=True).press("Enter")
    page.get_by_role("button", name=original_draft["name"], exact=True).press("Enter")
    expect(page.get_by_label("Workflow name")).to_have_value(original_draft["name"])
    comparison = page.get_by_label("Published revision to compare")
    compare = page.get_by_role("button", name="Compare revisions", exact=True)
    comparison.fill("1")
    compare.press("Enter")
    expect(page.get_by_role("list", name="Workflow changes")).to_contain_text("Node changed · selected · fields")
    assert call(base, PATH + "/draft", token=reviewer)["workflow"] == original_draft

    page.get_by_label("Published revision to restore").fill("1")
    page.get_by_role("button", name="Review restoration", exact=True).press("Enter")
    restore = page.get_by_role("button", name="Restore as draft", exact=True)
    expect(restore).to_be_focused()
    with page.expect_response(lambda response: response.url.endswith(PATH + "/draft/restore")) as restored:
        restore.press("Enter")
    restoration = restored.value
    assert restoration.ok
    assert restoration.json() == {"generation": 2, "base_revision": 2, "source_revision": 1}
    expect(page.get_by_label("Workflow name")).to_have_value(prior["name"])
    expect(page.locator("#revision-label")).to_have_text("Draft generation 2 · Published revision 2")
    comparison.fill("1")
    compare.press("Enter")
    expect(page.locator("#draft-comparison-status")).to_have_text("No changes.")
    assert call(base, PATH, token=reviewer)["workflow"] == current

    with page.expect_response(lambda response: response.url.endswith("/api/runs") and
                              response.request.method == "POST") as old_run:
        page.get_by_role("button", name="Run published revision", exact=True).press("Enter")
    whole = wait_run(base, operator, old_run.value.json()["run_id"])
    assert whole["revision"] == 2 and whole["output"]["descendant"]["value"] == 20
    page.get_by_role("button", name="Review publication", exact=True).press("Enter")
    confirm = page.get_by_role("button", name="Publish reviewed draft", exact=True)
    expect(confirm).to_be_focused()
    assert call(base, PATH, token=reviewer)["revision"] == 2
    confirm.press("Enter")
    expect(page.locator("#draft-status")).to_have_text("Published revision 3.")
    assert call(base, PATH, token=reviewer)["workflow"] == prior
    call(base, PATH + "/draft/restore", token=reviewer, method="POST", status=409,
         payload=restoration.request.post_data_json)

    with page.expect_response(lambda response: response.url.endswith("/api/runs") and
                              response.request.method == "POST") as new_run:
        page.get_by_role("button", name="Run published revision", exact=True).press("Enter")
    final = wait_run(base, operator, new_run.value.json()["run_id"])
    assert final["revision"] == 3 and final["output"]["descendant"]["value"] == 10
    return restoration.request.post_data_json, restoration.json(), partial, whole["id"], final["id"]


def recover(page, base, tokens, trail):
    body, receipt, initial, earlier, latest = trail
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    expect(page.get_by_label("Workflow name")).to_have_value("Historical source")
    assert call(base, PATH + "/draft/restore", token=operator, method="POST", payload=body) == receipt
    assert call(base, PATH, token=operator)["revision"] == 3
    assert call(base, f"/api/runs/{earlier}", token=operator)["revision"] == 2
    assert call(base, f"/api/runs/{latest}", token=operator)["revision"] == 3
    replay = call(base, f'/api/runs/{initial["id"]}/replay', token=operator, method="POST", status=202)
    result = wait_run(base, operator, replay["run_id"])
    assert result["revision"] == 2 and result["output"] == initial["output"]
    assert result["partial"] == initial["partial"] and result["replay_of"] == initial["id"]
    profile = signin(base, "alpha", tokens["alpha"])
    call(base, PATH + "/draft/restore", token=profile, method="POST", status=403, payload=body)


def main():
    with TemporaryDirectory(prefix="reddington-revision-lifecycle-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        tokens["reviewer"] = token_hex(32)
        accounts = json.loads(authority.read_text())
        accounts.append({"id": "reviewer", "role": "operator", "profile": None,
                         "token_sha256": sha256(tokens["reviewer"].encode()).hexdigest()})
        authority.write_text(json.dumps(accounts))
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with sync_playwright() as api:
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            for width, height in VIEWPORTS:
                database = root / f"lifecycle-{width}.sqlite"
                page = browser.new_page(viewport={"width": width, "height": height})
                page.set_default_timeout(7000)
                errors = []
                page.on("pageerror", lambda error: errors.append(str(error)))
                with launch(test_binary(), database) as base:
                    trail = stage(page, base, tokens)
                with launch(test_binary(), database) as base:
                    recover(page, base, tokens, trail)
                assert not errors, errors
                page.close()
            browser.close()
    print(json.dumps({"viewports": VIEWPORTS, "comparison_before_and_after_restore": True,
                      "publish_requires_confirmation": True, "restart_receipt_and_partial_replay": True,
                      "earlier_and_later_runs_pinned": True, "actor_and_profile_bound": True}))


if __name__ == "__main__":
    main()
