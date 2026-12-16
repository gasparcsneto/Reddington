"""Chromium acceptance for saved drafts and explicitly reviewed publication."""

from copy import deepcopy
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    status = page.locator("#draft-status")
    revision = page.locator("#revision-label")
    name = page.get_by_label("Workflow name")
    overview = page.get_by_text("Workflow draft", exact=True)
    expect(overview).to_be_visible()
    overview.press("Enter")
    page.get_by_role("button", name="Edit as draft", exact=True).press("Enter")
    expect(revision).to_have_text("Unsaved draft · No published revision")
    expect(page.get_by_role("button", name="Run published revision")).to_be_disabled()

    name.fill("Saved without publication")
    page.get_by_role("button", name="Save draft", exact=True).press("Enter")
    expect(status).to_have_text("Draft saved.")
    expect(revision).to_have_text("Draft generation 1 · No published revision")
    workflow = page.locator("#draft-workflow-id").input_value()
    path = f"/api/workflows/{workflow}"
    call(base, path, token=operator, status=404)
    assert call(base, path + "/draft", token=operator)["generation"] == 1
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    operator = sign_in(page, base, tokens, "operator")
    recovery = page.get_by_text("Open saved draft", exact=True)
    expect(recovery).to_be_visible()
    recovery.press("Enter")
    page.locator("#draft-workflow-id").fill(workflow)
    page.get_by_role("button", name="Open draft", exact=True).press("Enter")
    expect(name).to_have_value("Saved without publication")
    expect(status).to_have_text("Saved draft opened.")

    publish = page.get_by_role("button", name="Publish reviewed draft", exact=True)
    page.get_by_role("button", name="Review publication", exact=True).press("Enter")
    expect(publish).to_be_focused()
    call(base, path, token=operator, status=404)
    calls = []

    def lose_ack(route):
        response = route.fetch()
        assert response.ok and response.json()["revision"] == 1
        calls.append(route.request.post_data_json)
        route.abort("failed")

    page.route(f"**{path}/draft/publish", lose_ack, times=1)
    publish.press("Enter")
    expect(status).to_contain_text("Retry to recover the receipt")
    with page.expect_response(lambda r: r.url.endswith("/draft/publish")) as retry:
        page.get_by_role("button", name="Retry publication", exact=True).press("Enter")
    assert retry.value.request.post_data_json == calls[0]
    expect(status).to_have_text("Published revision 1.")

    name.fill("A local edit")
    with page.expect_response(lambda r: r.url.endswith("/api/runs") and r.request.method == "POST") as run:
        page.get_by_role("button", name="Run published revision").press("Enter")
    assert run.value.request.post_data_json["revision"] == 1
    assert call(base, path, token=operator)["workflow"]["name"] == "Saved without publication"
    expect(page.locator("#run-state")).to_contain_text("succeeded")

    page.get_by_role("button", name="Save draft", exact=True).press("Enter")
    expect(revision).to_have_text("Draft generation 2 · Published revision 1")
    other = deepcopy(call(base, path, token=operator)["workflow"])
    other["name"] = "Published elsewhere"
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": other, "expected_revision": 1})
    page.get_by_role("button", name="Review publication", exact=True).press("Enter")
    publish.press("Enter")
    expect(status).to_contain_text("Publication conflicted")
    expect(name).to_have_value("A local edit")
    page.get_by_role("button", name="Rebase draft", exact=True).press("Enter")
    expect(status).to_contain_text("Base updated")
    page.get_by_role("button", name="Save draft", exact=True).press("Enter")
    expect(revision).to_have_text("Draft generation 3 · Published revision 2")
    page.get_by_role("button", name="Review publication", exact=True).press("Enter")
    publish.press("Enter")
    expect(status).to_have_text("Published revision 3.")
    assert call(base, path, token=operator)["workflow"]["name"] == "A local edit"
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")

    empty = {"id": "empty-draft", "name": "Empty draft", "schema_version": 1, "nodes": [], "edges": []}
    call(base, "/api/workflows/empty-draft/draft", method="PUT", token=operator,
         payload={"workflow": empty, "expected_generation": None, "base_revision": None})
    page.locator("#draft-workflow-id").fill("empty-draft")
    page.get_by_role("button", name="Open draft", exact=True).press("Enter")
    expect(name).to_have_value("Empty draft")
    page.get_by_role("button", name="＋ Manual trigger", exact=True).press("Enter")
    expect(page.get_by_role("button", name="trigger Manual trigger")).to_be_focused()
    page.get_by_role("button", name="Save draft", exact=True).press("Enter")
    expect(revision).to_have_text("Draft generation 2 · No published revision")
    assert call(base, "/api/workflows/empty-draft/draft", token=operator)["workflow"]["nodes"][0]["kind"] == "manual"

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
    expect(page.locator("#workflow-draft-panel")).to_be_hidden()
    expect(page.locator("#open-workflow-draft")).to_be_hidden()
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-draft-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with sync_playwright() as api:
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            for width, height in VIEWPORTS:
                with launch(test_binary(), root / f"draft-{width}.sqlite") as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    page.set_default_timeout(7000)
                    exercise(page, base, tokens)
                    page.close()
            browser.close()
    print(json.dumps({"viewports": VIEWPORTS, "durable_draft": True, "pinned_run": True,
                      "publication_receipt_retry": True, "base_conflict": True, "empty_draft_recovery": True}))


if __name__ == "__main__":
    main()
