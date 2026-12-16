"""Chromium acceptance for paginated operator draft discovery."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in
from workflow_draft_api_smoke import save
from workflow_partial_execution_smoke import document

VIEWPORTS = [(1440, 900), (390, 844)]


def exercise(page, base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    for index in range(21):
        graph = document(index) | {"id": f"draft-{index:02}", "name": f"Candidate {index:02}"}
        save(base, operator, graph)
    published = document(1) | {"id": "published", "name": "Public workflow"}
    call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": published})
    requests, errors = [], []
    page.on("request", lambda request: requests.append(request.url)
            if "/api/workflow-drafts" in request.url else None)
    page.on("pageerror", lambda error: errors.append(str(error)))

    operator = sign_in(page, base, tokens, "operator")
    overview = page.get_by_text("Saved drafts", exact=True)
    expect(overview).to_be_visible()
    expect(page.locator("#workflows").get_by_role("button", name="Public workflow", exact=True)).to_be_visible()
    assert not requests
    overview.press("Enter")
    catalog = page.get_by_role("list", name="Saved workflow drafts")
    expect(catalog.get_by_role("button")).to_have_count(20)
    expect(catalog).to_contain_text("draft-00 · Generation 1 · No base revision · Unpublished")
    expect(page.locator("#workflows").get_by_role("button", name="Candidate 00", exact=True)).to_have_count(0)
    page.get_by_role("button", name="More drafts").press("Enter")
    expect(catalog.get_by_role("button")).to_have_count(21)
    expect(page.get_by_role("button", name="More drafts")).to_be_hidden()
    assert requests == [base + "/api/workflow-drafts", base + "/api/workflow-drafts?after=draft-19"]

    graph = document(50) | {"id": "draft-20", "name": "New saved generation"}
    save(base, operator, graph, generation=1)
    catalog.get_by_role("button", name="Candidate 20", exact=True).press("Enter")
    expect(page.get_by_label("Workflow name")).to_have_value("New saved generation")
    expect(page.locator("#revision-label")).to_have_text("Draft generation 2 · No published revision")
    expect(page.get_by_role("button", name="Run published revision")).to_be_disabled()
    expect(catalog.get_by_role("button", name="Candidate 20", exact=True)).to_have_attribute("aria-current", "true")
    page.get_by_role("button", name="Refresh saved drafts", exact=True).press("Enter")
    expect(catalog.get_by_role("button")).to_have_count(20)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    count = len(requests)
    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
    expect(page.locator("#open-workflow-draft")).to_be_hidden()
    assert len(requests) == count and not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-draft-list-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        with sync_playwright() as api:
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            for width, height in VIEWPORTS:
                with launch(test_binary(), root / f"catalog-{width}.sqlite") as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    page.set_default_timeout(7000)
                    exercise(page, base, tokens)
                    page.close()
            browser.close()
    print(json.dumps({"viewports": VIEWPORTS, "paged_drafts": True,
                      "latest_generation": True, "profile_isolated": True}))


if __name__ == "__main__":
    main()
