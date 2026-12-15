"""Exercise byte-preserving bundle import/export with keyboard and mobile layout."""

from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_call_smoke import child, parent
from workflow_portability_smoke import EXPORT, bundle_request

VIEWPORTS = [(1440, 900), (390, 844)]


def login(page, base, identity, token):
    page.goto(base)
    page.get_by_label("Operator or profile ID").fill(identity)
    page.get_by_label("Access token").fill(token)
    with page.expect_response(lambda response: response.url.endswith("/api/session") and response.request.method == "POST") as result:
        page.get_by_role("button", name="Sign in").press("Enter")
    assert result.value.status == 200
    return result.value.json()["token"]


def fixture(base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    for document in (child(314), parent(1)):
        call(base, "/api/workflows", token=operator, method="POST", status=201,
             payload={"workflow": document})
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": child(999), "expected_revision": 1})
    call(base, "/api/workflows", token=operator, method="POST", status=201,
         payload={"workflow": parent(2), "expected_revision": 1})
    return operator


def upload(page, data):
    page.get_by_label("Workflow bundle file").set_input_files({
        "name": "portable.json", "mimeType": "application/json", "buffer": data,
    })


def exercise(page, base, tokens):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    operator = fixture(base, tokens)
    source = bundle_request(base, EXPORT, token=operator)
    operator = login(page, base, "operator", tokens["operator"])
    page.get_by_role("navigation", name="Saved workflows").get_by_role(
        "button", name="Call pinned workflow", exact=True,
    ).press("Enter")
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    transfer = page.get_by_text("Workflow import and export", exact=True)
    transfer.press("Enter")
    expect(transfer).to_be_focused()
    page.get_by_label("Revision to export").fill("1")
    with page.expect_download() as pending:
        page.get_by_role("button", name="Download bundle").press("Enter")
    download = pending.value
    assert download.suggested_filename == "parent-r1.reddington.json"
    assert download.path().read_bytes() == source
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    page.get_by_label("Destination namespace").fill("adopt")
    preview = page.get_by_role("button", name="Preview import")
    apply = page.get_by_role("button", name="Import publications")
    upload(page, b"not json")
    preview.press("Enter")
    expect(page.locator("#bundle-import-status")).to_contain_text("invalid or duplicate JSON")
    expect(apply).to_be_hidden()
    upload(page, source + b"\n")
    preview.press("Enter")
    expect(page.locator("#bundle-review-heading")).to_be_focused()
    expect(page.locator("#bundle-sha")).to_have_text(sha256(source + b"\n").hexdigest())
    expect(page.locator("#bundle-mappings")).to_contain_text("child r1")
    expect(page.locator("#bundle-mappings")).to_contain_text("adopt-01 r1")
    call(base, "/api/workflows/adopt-02", token=operator, status=404)
    page.get_by_label("Destination namespace").fill("other")
    expect(apply).to_be_hidden()
    page.get_by_label("Destination namespace").fill("adopt")
    preview.press("Enter")
    expect(apply).to_be_visible()
    page.get_by_role("button", name="Cancel import review").press("Enter")
    expect(preview).to_be_focused()
    expect(apply).to_be_hidden()
    preview.press("Enter")
    expect(apply).to_be_visible()
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
    apply.press("Enter")
    expect(page.locator("#bundle-import-status")).to_contain_text("Imported 2 publications")
    accepted = page.get_by_role("button", name="Open imported workflow")
    expect(accepted).to_be_focused()
    expect(page.locator("#revision-label")).to_have_text("Revision 2")
    call(base, "/api/workflows/adopt-02", token=operator)
    assert call(base, "/api/workflows/adopt-02/runs", token=operator) == []
    preview.press("Enter")
    apply.press("Enter")
    expect(page.locator("#bundle-import-status")).to_contain_text("Already imported")
    upload(page, source)
    preview.press("Enter")
    expect(page.locator("#bundle-import-status")).to_contain_text("namespace already contains")
    expect(apply).to_be_hidden()
    upload(page, source + b"\n")
    preview.press("Enter")
    apply.press("Enter")
    accepted.press("Enter")
    expect(page.locator("#revision-label")).to_have_text("Revision 1")
    expect(page.locator("#workflows [aria-current='true']")).to_have_text("Call pinned workflow")
    assert call(base, "/api/workflows/adopt-02/runs", token=operator) == []
    publication = call(base, "/api/workflows/adopt-02?revision=1", token=operator)
    target = next(node for node in publication["workflow"]["nodes"] if node["kind"] == "call")
    assert (target["workflow_id"], target["revision"]) == ("adopt-01", 1)
    page.get_by_role("textbox", name="JSON object", exact=True).fill('{"amount":1.0}')
    with page.expect_response(lambda response: response.url.endswith("/api/runs") and response.status == 202) as queued:
        page.get_by_role("button", name="Run workflow", exact=True).press("Enter")
    run_id = queued.value.json()["run_id"]
    expect(page.locator("#run-state")).to_have_text(f"#{run_id} · succeeded")
    view = call(base, f"/api/runs/{run_id}", token=operator)
    leaf = view["output"]["call"]["outputs"]["leaf"]
    assert leaf == {"amount": 1.0, "value": 314}
    assert type(leaf["amount"]) is float
    assert not errors, errors


def main():
    with TemporaryDirectory(prefix="reddington-studio-portability-") as directory, patch.dict(os.environ), sync_playwright() as app:
        root = Path(directory)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        browser = app.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            with launch(test_binary(), root / f"{width}.sqlite", stderr=subprocess.DEVNULL) as base:
                page = browser.new_page(viewport={"width": width, "height": height},
                                        is_mobile=width < 500, has_touch=width < 500, accept_downloads=True)
                page.set_default_timeout(7_000)
                exercise(page, base, tokens)
                page.context.close()
                page = browser.new_page(viewport={"width": width, "height": height})
                login(page, base, "alpha", tokens["alpha"])
                expect(page.locator("#workspace")).to_have_attribute("data-role", "profile")
                expect(page.get_by_text("Workflow import and export", exact=True)).to_be_hidden()
                page.context.close()
        print(json.dumps({"studio_workflow_portability": "passed", "chromium": browser.version,
                          "viewports": VIEWPORTS, "explicit_revision": 1, "activation": "manual"}))
        browser.close()


if __name__ == "__main__":
    main()
