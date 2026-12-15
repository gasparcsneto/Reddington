"""Exercise grant review, recipient discovery, and revocation through Chromium."""

from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import call
from memory_sharing_api_smoke import PRIVATE, ROUTE, configure, issue
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in


BODY = "<strong>synthetic shared note</strong>"


def open_panel(page, base, tokens, account):
    token = sign_in(page, base, tokens, account)
    page.get_by_text("Local agent", exact=True).press("Enter")
    page.get_by_text("Shared memory", exact=True).press("Enter")
    expect(page.locator("#memory-share-status")).to_have_text("Shared memory refreshed.")
    return token


def exercise(browser, base, tokens, viewport):
    owner = browser.new_page(viewport=viewport, timezone_id="America/Sao_Paulo")
    recipient = browser.new_page(viewport=viewport, timezone_id="America/Sao_Paulo")
    peer = browser.new_page(viewport=viewport)
    errors, owner_requests, recipient_reads = [], [], []
    for page in (owner, recipient, peer):
        page.on("pageerror", lambda error: errors.append(str(error)))

    def trace_owner(request):
        if request.method in {"POST", "DELETE"} and ROUTE in request.url:
            owner_requests.append((request.method, request.url, request.post_data_json))

    def trace_recipient(request):
        if request.method == "GET" and ROUTE + "/" in request.url and not request.url.endswith("/outgoing"):
            recipient_reads.append(request.url)

    owner.on("request", trace_owner)
    recipient.on("request", trace_recipient)
    source_token = open_panel(owner, base, tokens, "source")
    call(base, PRIVATE, token=source_token, method="PUT", payload={"value": "previous revision"})
    owner.get_by_text("Share a note", exact=True).press("Enter")
    owner.get_by_label("Source note key").fill("private-key")
    account = owner.get_by_label("Recipient account")
    account.fill("recipient")
    owner.get_by_label("Recipient profile").fill("beta")
    deadline = (datetime.now(timezone.utc) + timedelta(days=1)).replace(microsecond=123000)
    iso = deadline.isoformat(timespec="milliseconds").replace("+00:00", "Z")
    owner.get_by_label("Grant expiry (UTC)", exact=True).fill(iso[:-1])
    review = owner.get_by_role("button", name="Review grant", exact=True)
    confirm = owner.get_by_role("button", name="Confirm sharing")
    summary = owner.get_by_role("region", name="Review grant")
    review.press("Enter")
    expect(confirm).to_be_focused()
    expect(summary).to_contain_text("alpha / private-key")
    expect(summary).to_contain_text("recipient in beta")
    expect(summary).to_contain_text("Read only")
    expect(summary.locator("time")).to_have_attribute("datetime", iso)
    expect(summary).not_to_contain_text("previous revision")
    assert owner.evaluate("document.documentElement.scrollWidth === innerWidth")
    assert owner_requests == []

    account.fill("peer")
    expect(confirm).to_be_hidden()
    account.fill("recipient")
    review.press("Enter")
    expect(confirm).to_be_focused()
    call(base, PRIVATE, token=source_token, method="PUT", payload={"value": BODY})
    confirm.press("Enter")
    expect(owner.locator("#memory-share-status")).to_have_text("memory share source revision changed")
    expect(confirm).to_be_hidden()
    expect(owner.get_by_role("list", name="Sent grants")).to_have_text("No active sent grants.")

    review.press("Enter")
    expect(confirm).to_be_focused()
    confirm.press("Enter")
    revoke = owner.get_by_role("button", name="Revoke access to private-key")
    expect(revoke).to_be_visible()
    expect(owner.locator("#memory-share-status")).to_have_text("Memory shared.")
    assert len(owner_requests) == 2
    assert owner_requests[0][2]["revision"] != owner_requests[1][2]["revision"]
    assert owner_requests[1][2]["expires_ms"] == int(deadline.timestamp() * 1000)

    open_panel(recipient, base, tokens, "recipient")
    received = recipient.get_by_role("button", name="Open private-key from alpha")
    expect(received).to_be_visible()
    assert recipient_reads == []
    shared_value = recipient.get_by_label("Shared note value", exact=True)
    expect(shared_value).to_be_hidden()
    received.press("Enter")
    expect(shared_value).to_have_text(BODY)
    expect(shared_value).to_be_focused()
    assert len(recipient_reads) == 1 and not shared_value.locator("strong").count()
    assert recipient.evaluate("document.documentElement.scrollWidth === innerWidth")

    open_panel(peer, base, tokens, "peer")
    expect(peer.get_by_role("list", name="Received notes")).to_have_text("No received notes.")
    expect(peer.get_by_label("Shared note value", exact=True)).to_be_hidden()

    revoke.press("Enter")
    confirm_revoke = owner.get_by_role("button", name="Confirm revocation")
    expect(confirm_revoke).to_be_focused()
    expect(owner.get_by_role("region", name="Revoke grant")).to_contain_text("private-key · recipient in beta")
    owner.get_by_role("button", name="Cancel revocation").press("Enter")
    assert all(method != "DELETE" for method, _, _ in owner_requests)
    revoke.press("Enter")
    confirm_revoke.press("Enter")
    expect(revoke).to_be_hidden()
    expect(owner.locator("#memory-share-status")).to_have_text("Grant revoked.")
    received.press("Enter")
    expect(recipient.locator("#memory-share-status")).to_have_text("Resource not found")
    expect(shared_value).to_be_hidden()
    recipient.get_by_role("button", name="Refresh shares").press("Enter")
    expect(recipient.get_by_role("list", name="Received notes")).to_have_text("No received notes.")

    revision = owner_requests[1][2]["revision"]
    for index in range(11):
        issue(base, source_token, revision, f"page-{index}")
    for page, heading, continuation in [(recipient, "Received notes", "More received notes"),
                                         (owner, "Sent grants", "More sent grants")]:
        page.get_by_role("button", name="Refresh shares").press("Enter")
        items = page.get_by_role("list", name=heading).get_by_role("listitem")
        expect(items).to_have_count(10)
        more = page.get_by_role("button", name=continuation)
        more.press("Enter")
        expect(items).to_have_count(11)
        expect(more).to_be_hidden()

    peer.get_by_role("button", name="Sign out").press("Enter")
    expect(peer.get_by_label("Access token")).to_be_visible()
    sign_in(peer, base, tokens, "ordinary")
    peer.get_by_text("Local agent", exact=True).press("Enter")
    expect(peer.get_by_text("Shared memory", exact=True)).to_be_hidden()
    assert not errors, errors
    for page in (owner, recipient, peer):
        page.context.close()


def main():
    sizes = [(1440, 900), (390, 844)]
    with TemporaryDirectory(prefix="reddington-sharing-studio-") as directory, sync_playwright() as api:
        root = Path(directory)
        authority = root / "authority.json"
        tokens = configure(authority)
        browser = api.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
            args=["--no-sandbox"],
        )
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(authority)}):
            for width, height in sizes:
                with launch(test_binary(), root / f"studio-{width}.sqlite", worker_mode="external") as base:
                    exercise(browser, base, tokens, {"width": width, "height": height})
        browser.close()
    print(json.dumps({"sharing_studio": "passed", "viewports": sizes, "stale_review_blocked": True,
                      "literal_explicit_read": True, "same_profile_peer_denied": True,
                      "confirmed_revocation": True, "catalog_pagination": True}))


if __name__ == "__main__":
    main()
