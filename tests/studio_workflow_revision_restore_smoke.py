"""Chromium acceptance for explicit and recoverable workflow restoration."""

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
from workflow_draft_api_smoke import save
from workflow_partial_execution_smoke import document


def exercise(page, base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    reviewer = signin(base, "reviewer", tokens["reviewer"])
    historic = document(1) | {"name": "Historical workflow"}
    active = document(2) | {"name": "Active workflow"}
    other = document(3) | {"id": "separate", "name": "Separate workflow"}
    path = f'/api/workflows/{active["id"]}'
    endpoint = path + "/draft/restore"
    publish(base, operator, historic)
    publish(base, operator, active, expected=1)
    publish(base, operator, other)
    run = call(base, "/api/runs", token=operator, method="POST", payload={"workflow_id": active["id"], "input": {}}, status=202)

    requests, errors = [], []
    page.on("request", lambda request: requests.append(request))
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = sign_in(page, base, tokens, "operator")
    expect(page.locator("#workspace")).to_be_visible()
    current = page.get_by_role("button", name="Active workflow", exact=True)
    name = page.get_by_label("Workflow name")
    panel = page.get_by_text("Workflow draft", exact=True)
    source = page.get_by_label("Published revision to restore")
    review = page.get_by_role("button", name="Review restoration", exact=True)
    confirm = page.get_by_role("button", name="Restore as draft", exact=True)
    retry = page.get_by_role("button", name="Retry restoration", exact=True)
    status = page.locator("#draft-restore-status")

    def choose_revision():
        source.fill("1")
        review.press("Enter")
        expect(confirm).to_be_focused()

    current.press("Enter")
    expect(name).to_have_value("Active workflow")
    panel.press("Enter")
    expect(source).to_have_value("")
    name.fill("Unsaved local change")
    expect(review).to_be_disabled()
    expect(name).to_have_value("Unsaved local change")
    current.press("Enter")
    expect(name).to_have_value("Active workflow")
    expect(source).to_be_visible()

    choose_revision()
    expect(page.locator("#draft-restore-summary")).to_have_text(
        "Copy revision 1 of partial-fixture. Create a new draft. Revision 2 stays published.")
    assert all(not request.url.endswith(endpoint) for request in requests)
    confirm.press("Enter")
    expect(name).to_have_value("Historical workflow")
    expect(page.locator("#revision-label")).to_have_text("Draft generation 1 · Published revision 2")
    assert call(base, path, token=operator)["workflow"] == active
    assert call(base, f'/api/runs/{run["run_id"]}', token=operator)["revision"] == 2

    choose_revision()
    newer = historic | {"name": "Concurrent draft"}
    save(base, reviewer, newer, generation=1, revision=2)
    confirm.press("Enter")
    expect(status).to_contain_text("The draft or published revision changed.")
    expect(name).to_have_value("Historical workflow")
    picker = page.get_by_text("Saved drafts", exact=True)
    picker.press("Enter")
    page.get_by_role("button", name="Concurrent draft", exact=True).press("Enter")
    expect(name).to_have_value("Concurrent draft")

    def lose_response(route):
        response = route.fetch()
        assert response.ok and response.json()["generation"] == 3
        route.abort("failed")

    page.route("**/draft/restore", lose_response, times=1)
    choose_revision()
    confirm.press("Enter")
    expect(retry).to_be_enabled()
    expect(status).to_contain_text("Retry to recover the same receipt.")
    latest = newer | {"name": "After lost response"}
    save(base, reviewer, latest, generation=3, revision=2)
    retry.press("Enter")
    expect(status).to_contain_text("Restored draft generation 3. The current editor was kept.")
    expect(name).to_have_value("Concurrent draft")
    assert call(base, path + "/draft", token=operator)["workflow"] == latest
    posts = [request.post_data_json for request in requests if request.url.endswith(endpoint)]
    assert len(posts) == 4 and posts[0]["expected_generation"] is None
    assert posts[-1] == posts[-2] and posts[-1]["expected_generation"] == 2
    assert all(post["source_revision"] == 1 and post["expected_revision"] == 2 for post in posts)
    assert not any(request.method == "POST" and request.url.endswith(("/draft/publish", "/api/workflows"))
                   for request in requests)

    # An unanswered request must never install content after the operator switches workflow.
    page.get_by_role("button", name="Refresh saved drafts", exact=True).press("Enter")
    page.get_by_role("button", name="After lost response", exact=True).press("Enter")
    expect(name).to_have_value("After lost response")
    page.evaluate("""() => {
      const send = window.fetch.bind(window)
      window.fetch = (url, options) => {
        if (!url.endsWith('/draft/restore')) return send(url, options)
        return send(url, options).then(response => new Promise(resolve => {
          window.finishRestore = () => resolve(response)
        }))
      }
    }""")
    choose_revision()
    confirm.press("Enter")
    page.wait_for_function("() => typeof window.finishRestore === 'function'")
    page.get_by_role("button", name="Separate workflow", exact=True).press("Enter")
    expect(name).to_have_value("Separate workflow")
    page.evaluate("window.finishRestore()")
    expect(status).to_be_empty()
    expect(name).to_have_value("Separate workflow")
    assert call(base, path + "/draft", token=operator)["generation"] == 5

    # Reject a late response before the sign-out request has even completed.
    publish(base, reviewer, other | {"name": "Separate publication"}, expected=1)
    page.get_by_role("button", name="Separate workflow", exact=True).press("Enter")
    expect(name).to_have_value("Separate publication")
    page.evaluate("""() => {
      const send = window.fetch.bind(window)
      window.finishRestore = undefined
      window.fetch = (url, options) => {
        if (url === '/api/session' && options?.method === 'DELETE') {
          return new Promise(resolve => {
            window.finishLogout = () => resolve(send(url, options))
          })
        }
        return send(url, options)
      }
    }""")
    choose_revision()
    confirm.press("Enter")
    page.wait_for_function("() => typeof window.finishRestore === 'function'")
    page.get_by_role("button", name="Sign out", exact=True).press("Enter")
    page.wait_for_function("() => typeof window.finishLogout === 'function'")
    expect(page.get_by_role("form", name="Restore workflow revision")).to_be_hidden()
    page.evaluate("window.finishRestore()")
    expect(page.locator("#draft-open-button")).to_be_enabled()
    expect(name).to_have_value("Separate publication")
    expect(status).to_be_empty()
    page.evaluate("window.finishLogout()")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
    expect(page.get_by_role("form", name="Restore workflow revision")).to_be_hidden()
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth + 1")
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-restore-") as scratch, patch.dict(os.environ):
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
                with launch(test_binary(), root / f"restore-{width}.sqlite") as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    page.set_default_timeout(7000)
                    exercise(page, base, tokens)
                    page.close()
            browser.close()
    print(json.dumps({"viewports": VIEWPORTS, "keyboard": True, "unsaved_preserved": True,
                      "two_operators": True, "durable_receipt_retry": True, "switch_and_logout_ignore_late_response": True,
                      "active_publication_preserved": True, "run_revision_preserved": True}))


if __name__ == "__main__":
    main()
