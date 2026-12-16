"""Chromium acceptance for pinned, read-only draft comparison."""

from copy import deepcopy
from hashlib import sha256
import json
import os
from secrets import token_hex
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


def publish(base, operator, workflow, expected=None):
    return call(base, "/api/workflows", token=operator, method="POST", status=201,
                payload={"workflow": workflow, "expected_revision": expected})


def exercise(page, base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    before = document(7)
    for index in range(22):
        node = f"change-{index:02}"
        before["nodes"].append({"id": node, "kind": "set", "fields": {"score": 7}})
        before["edges"].append({"from": "start", "from_port": "main", "to": node, "to_port": "main"})
    workflow = before["id"]
    path = f"/api/workflows/{workflow}"
    publish(base, operator, before)
    draft = deepcopy(before)
    draft["name"] = "Synthetic saved draft"
    for node in draft["nodes"][5:]:
        node["fields"]["score"] = 8
    draft["nodes"][-1]["fields"]["hidden"] = "synthetic private marker"
    draft["nodes"].append({"id": "new-node", "kind": "set", "fields": {"score": 8}})
    draft["edges"].append({"from": "start", "from_port": "main", "to": "new-node", "to_port": "main"})
    draft["nodes"].append({"id": "<b>literal-node</b>", "kind": "set", "fields": {"score": 8}})
    save(base, operator, draft, revision=1)
    newer = before | {"name": "Published revision two"}
    publish(base, operator, newer, expected=1)

    requests, errors = [], []
    page.on("request", lambda request: requests.append((request.method, request.url)))
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    page.get_by_text("Saved drafts", exact=True).press("Enter")
    catalog = page.get_by_role("list", name="Saved workflow drafts")
    catalog.get_by_role("button", name="Synthetic saved draft", exact=True).press("Enter")
    revision = page.get_by_label("Published revision to compare")
    compare = page.get_by_role("button", name="Compare revisions", exact=True)
    changes = page.get_by_role("list", name="Workflow changes")
    status = page.locator("#draft-comparison-status")
    more = page.get_by_role("button", name="More changes", exact=True)

    expect(revision).to_have_value("2")
    expect(page.locator("#revision-label")).to_have_text("Draft generation 1 · Published revision 2")
    revision.fill("1")
    mark = len(requests)
    compare.press("Enter")
    expect(page.locator("#draft-comparison-pair")).to_have_text("Draft generation 1 · Published revision 1")
    expect(changes.get_by_role("listitem")).to_have_count(20)
    expect(changes).to_contain_text("Workflow field changed · name")
    expect(changes).to_contain_text("Node changed · change-00 · fields")
    expect(changes).to_contain_text("Node added · <b>literal-node</b>")
    expect(changes.locator("b")).to_have_count(0)
    expect(status).to_have_text("20 changes shown. More changes are available.")
    more.press("Enter")
    expect(changes.get_by_role("listitem")).to_have_count(26)
    expect(changes).to_contain_text("Node added · new-node")
    expect(changes).to_contain_text("Connection changed · start port main → new-node port main · 0 → 1")
    expect(changes).not_to_contain_text("synthetic private marker")
    expect(more).to_be_hidden()
    assert requests[mark:] == [
        ("GET", base + path + "/draft/1/comparison/1"),
        ("GET", base + path + "/draft/1/comparison/1?after=20"),
    ]
    expect(page.locator("#revision-label")).to_have_text("Draft generation 1 · Published revision 2")
    expect(page.get_by_label("Workflow name")).to_have_value("Synthetic saved draft")
    assert call(base, path + "/draft", token=operator)["generation"] == 1
    assert call(base, path, token=operator)["revision"] == 2

    revision.fill("2")
    expect(changes.get_by_role("listitem")).to_have_count(0)
    revision.fill("1")
    compare.press("Enter")
    expect(more).to_be_visible()
    other_operator = signin(base, "reviewer", tokens["reviewer"])
    save(base, other_operator, draft | {"name": "Another generation"}, generation=1, revision=2)
    more.press("Enter")
    expect(status).to_have_text("The saved draft generation changed. Reopen the saved draft and compare again.")
    expect(changes.get_by_role("listitem")).to_have_count(0)
    expect(page.get_by_role("button", name="Publish reviewed draft")).to_be_hidden()

    catalog.get_by_role("button", name="Synthetic saved draft", exact=True).press("Enter")
    expect(page.get_by_label("Workflow name")).to_have_value("Another generation")
    compare.press("Enter")
    expect(changes.get_by_role("listitem")).to_have_count(20)
    deferred = []
    page.route("**/draft/2/comparison/2", lambda route: deferred.append(route), times=1)
    with page.expect_request("**/draft/2/comparison/2"):
        compare.press("Enter")
    expect(status).to_have_text("Loading changes…")
    revision.fill("1")
    deferred[0].fulfill(json={"workflow_id": workflow, "generation": 2, "revision": 2,
                              "items": [{"kind": "node_added", "node": "late"}], "next_after": None})
    expect(compare).to_be_enabled()
    expect(changes.get_by_role("listitem")).to_have_count(0)
    compare.press("Enter")
    expect(page.locator("#draft-comparison-pair")).to_have_text("Draft generation 2 · Published revision 1")
    expect(changes.get_by_role("listitem")).to_have_count(20)
    page.get_by_label("Workflow name").fill("Unsaved local edit")
    expect(changes.get_by_role("listitem")).to_have_count(0)
    expect(page.locator("#draft-comparison-help")).to_contain_text("Unsaved edits are outside the comparison.")
    expect(compare).to_be_disabled()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")

    catalog.get_by_role("button", name="Synthetic saved draft", exact=True).press("Enter")
    expect(page.get_by_label("Workflow name")).to_have_value("Another generation")
    page.evaluate("""() => {
      const send = window.fetch.bind(window)
      window.fetch = (url, options) => {
        if (url === '/api/session' && options?.method === 'DELETE') {
          return new Promise(resolve => {
            window.finishLogout = () => { resolve(send(url, options)) }
          })
        }
        if (url.endsWith('/draft/2/comparison/2')) {
          return send(url, options).then(response => new Promise(resolve => {
            window.finishComparison = () => { resolve(response) }
          }))
        }
        return send(url, options)
      }
    }""")
    compare.press("Enter")
    page.wait_for_function("typeof window.finishComparison === 'function'")
    expect(status).to_have_text("Loading changes…")
    page.get_by_role("button", name="Sign out").press("Enter")
    page.wait_for_function("typeof window.finishLogout === 'function'")
    expect(page.get_by_role("form", name="Compare workflow revisions")).to_be_hidden()
    page.evaluate("window.finishComparison()")
    expect(page.locator("#draft-open-button")).to_be_enabled()
    expect(changes.get_by_role("listitem")).to_have_count(0)
    page.evaluate("window.finishLogout()")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()

    reviewer = sign_in(page, base, tokens, "reviewer")
    unpublished = document(1) | {"id": "unpublished", "name": "Unpublished draft"}
    save(base, reviewer, unpublished)
    saved_drafts = page.get_by_text("Saved drafts", exact=True)
    expect(saved_drafts).to_be_visible()
    saved_drafts.press("Enter")
    page.get_by_role("button", name="Unpublished draft", exact=True).press("Enter")
    expect(page.get_by_label("Workflow name")).to_have_value("Unpublished draft")
    expect(revision).to_have_value("")
    expect(compare).to_be_disabled()
    expect(page.locator("#draft-comparison-help")).to_have_text("Publish a revision before comparing.")
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
    expect(page.get_by_role("form", name="Compare workflow revisions")).to_be_hidden()
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-compare-") as scratch, patch.dict(os.environ):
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
                with launch(test_binary(), root / f"comparison-{width}.sqlite") as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    page.set_default_timeout(7000)
                    exercise(page, base, tokens)
                    page.close()
            browser.close()
    print(json.dumps({"viewports": VIEWPORTS, "read_only": True, "pinned_pages": True,
                      "stale_generation": True, "revision_and_logout_races": True, "two_operators": True,
                      "unpublished_draft": True, "operator_scope": True}))


if __name__ == "__main__":
    main()
