"""Verify operator skill publication and optimistic grants in the Studio."""

import hashlib
import json
import os
from pathlib import Path
import secrets
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from skills_api_smoke import DRAFTS
from studio_mcp_workflow_smoke import sign_in

SKILL_ID = "field-notes"
MARKDOWN = '# Field notes\n\n<a href="/skill-admin-preview-probe">literal link</a>\n'
TURNS = "/api/agents/alpha/session-1/turns"


def two_operator_auth(file):
    tokens = auth_file(file)
    records = json.loads(file.read_text())
    secret = secrets.token_hex(32)
    records.append({"id": "reviewer", "role": "operator", "profile": None,
                    "token_sha256": hashlib.sha256(secret.encode()).hexdigest()})
    file.write_text(json.dumps(records))
    return {**tokens, "reviewer": secret}


def open_admin(page, base, tokens, account):
    token = sign_in(page, base, tokens, account)
    panel = page.locator("#skill-admin")
    panel.get_by_text("Manage skills", exact=True).press("Enter")
    expect(panel.get_by_role("button", name="Create draft")).to_be_visible()
    return panel, token


def create_draft(panel, *, head, markdown):
    fields = {
        "#skill-admin-id": SKILL_ID,
        "#skill-admin-title": "Field notes",
        "#skill-admin-text": markdown,
        "#skill-admin-head": str(head),
    }
    for field, value in fields.items():
        panel.locator(field).fill(value)
    panel.get_by_role("button", name="Create draft").press("Enter")
    expect(panel.get_by_label("Reviewed Markdown")).to_be_focused()


def open_saved(panel, reference):
    panel.get_by_text("Open a saved revision", exact=True).press("Enter")
    panel.locator("#skill-admin-saved-id").fill(reference["skill_id"])
    panel.locator("#skill-admin-saved-revision").fill(str(reference["revision"]))
    panel.locator("#skill-admin-saved-digest").fill(reference["package_sha256"])
    panel.get_by_role("button", name="Review saved revision").press("Enter")
    expect(panel.get_by_label("Reviewed Markdown")).to_be_focused()
    expect(panel.locator("#skill-admin-digest")).to_have_text(reference["package_sha256"])


def read_current_grant(panel, *, generation, revision, digest="—"):
    panel.locator("#skill-admin-profile").fill("alpha")
    panel.get_by_role("button", name="Check current access").press("Enter")
    expect(panel.locator("#skill-admin-grant-meta")).to_be_focused()
    expect(panel.locator("#skill-admin-generation")).to_have_text(str(generation))
    expect(panel.locator("#skill-admin-current-revision")).to_have_text(revision)
    expect(panel.locator("#skill-admin-current-digest")).to_have_text(digest)


def reopen_from_catalog(page, base, tokens, operator, reference):
    for number in range(10):
        package = {
            "manifest": {"schema_version": 1, "id": f"draft-{number}", "title": f"Draft {number}"},
            "markdown": "This text should only load on review.",
        }
        call(base, DRAFTS + "0", method="POST", payload=package, token=operator, status=201)

    inspected = []
    page.on("request", lambda request: inspected.append(request.url)
            if "/api/skills/revisions/" in request.url else None)
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    admin, _ = open_admin(page, base, tokens, "operator")
    catalog = admin.locator("#skill-admin-catalog")
    catalog.get_by_text("Saved revisions", exact=True).press("Enter")
    listing = catalog.get_by_role("list", name="Saved skill revisions")
    expect(listing.get_by_role("listitem")).to_have_count(10)
    expect(listing.get_by_role("listitem").first).to_contain_text("Submitted by operator · Draft")
    expect(catalog.get_by_role("button", name="Previous page")).to_be_disabled()
    assert not inspected

    catalog.get_by_role("button", name="Next page").press("Enter")
    expect(listing).to_be_focused()
    expect(listing.get_by_role("listitem")).to_have_count(1)
    expect(listing.get_by_role("listitem").first).to_contain_text("Published by operator")
    expect(catalog.get_by_role("button", name="Next page")).to_be_disabled()
    assert not inspected
    page.keyboard.press("Tab")
    entry = listing.get_by_role("button", name="Field notes · field-notes · r1")
    expect(entry).to_be_focused()
    page.keyboard.press("Enter")
    expect(admin.get_by_label("Reviewed Markdown")).to_be_focused()
    assert admin.get_by_label("Reviewed Markdown").text_content() == MARKDOWN
    expect(admin.locator("#skill-admin-digest")).to_have_text(reference["package_sha256"])
    assert inspected == [
        f'{base}/api/skills/revisions/{SKILL_ID}/1?package_sha256={reference["package_sha256"]}',
    ]
    catalog.get_by_role("button", name="Previous page").press("Enter")
    expect(listing).to_be_focused()
    expect(listing.get_by_role("listitem")).to_have_count(10)


def exercise(browser, base, tokens, width, height):
    page, peer, profile = [browser.new_page(viewport={"width": width, "height": height}) for _ in range(3)]
    failures, probe, publications, updates = [], [], [], []

    def trace(request):
        if request.url.endswith("/skill-admin-preview-probe"):
            probe.append(request.url)
        if request.method == "POST" and request.url.endswith("/api/skills/publications"):
            publications.append(request.post_data_json)
        if request.method == "PUT" and "/api/skills/grants/" in request.url:
            updates.append(request.post_data_json)

    for client in (page, peer, profile):
        client.on("pageerror", lambda error: failures.append(str(error)))
        client.on("request", trace)

    admin, token = open_admin(page, base, tokens, "operator")
    other, _ = open_admin(peer, base, tokens, "reviewer")
    profile_token = sign_in(profile, base, tokens, "alpha")
    profile.get_by_text("Local agent", exact=True).press("Enter")
    expect(profile.locator("#skill-admin")).to_be_hidden()
    expect(profile.locator("#agent-skill-choice").locator("option")).to_have_count(1)

    create_draft(admin, head=0, markdown=MARKDOWN)
    preview = admin.get_by_label("Reviewed Markdown")
    assert preview.text_content() == MARKDOWN
    assert not preview.locator("a").count() and not probe and not publications
    expect(admin.locator("#skill-admin-source")).to_have_text("operator · operator_upload")
    expect(admin.locator("#skill-admin-publication")).to_have_text("Draft")
    expect(admin.get_by_role("region", name="Profile access")).to_be_hidden()
    digest = admin.locator("#skill-admin-digest").text_content()
    reference = {"skill_id": SKILL_ID, "revision": 1, "package_sha256": digest}

    page.keyboard.press("Tab")
    expect(admin.get_by_role("button", name="Publish reviewed revision")).to_be_focused()
    page.keyboard.press("Enter")
    expect(admin.locator("#skill-admin-profile")).to_be_focused()
    expect(admin.locator("#skill-admin-publication")).to_have_text("Published by operator")
    assert publications == [reference]
    assert not call(base, "/api/agents/alpha/skills", token=profile_token)

    open_saved(other, reference)
    expect(other.locator("#skill-admin-publication")).to_have_text("Published by operator")
    read_current_grant(admin, generation=0, revision="No grant")
    read_current_grant(other, generation=0, revision="No grant")
    expect(admin.get_by_role("button", name="Revoke current grant")).to_be_disabled()
    page.keyboard.press("Tab")
    expect(admin.get_by_role("button", name="Grant reviewed revision")).to_be_focused()
    page.keyboard.press("Enter")
    expect(admin.locator("#skill-admin-generation")).to_have_text("1")
    expect(admin.locator("#skill-admin-current-digest")).to_have_text(digest)
    assert updates[0] == {"operation": "grant", "expected_generation": 0,
                          "revision": 1, "package_sha256": digest}

    other.get_by_role("button", name="Grant reviewed revision").press("Enter")
    expect(other.get_by_role("status")).to_have_text("Profile access changed. Check current access before trying again.")
    expect(other.locator("#skill-admin-current")).to_be_hidden()
    assert len(updates) == 2 and updates[0] == updates[1]
    read_current_grant(other, generation=1, revision="r1", digest=digest)
    expect(other.get_by_role("button", name="Grant reviewed revision")).to_be_disabled()

    skill = profile.get_by_role("region", name="Turn skill")
    skill.get_by_role("button", name="Refresh skills").press("Enter")
    choice = profile.locator("#agent-skill-choice")
    expect(choice).to_be_focused()
    choice.press("End")
    expect(choice).to_have_value(SKILL_ID)
    skill.get_by_role("button", name="Review skill").press("Enter")
    expect(skill.get_by_label("Skill Markdown")).to_have_text(MARKDOWN.strip())
    skill.get_by_role("button", name="Use reviewed skill").press("Enter")
    profile.get_by_label("Prompt", exact=True).fill("Record the authorized notes")
    send = profile.get_by_role("button", name="Send turn")
    send.press("Enter")
    expect(profile.locator("#agent-skill-recorded-digest")).to_have_text(digest)

    other.get_by_role("button", name="Revoke current grant").press("Enter")
    expect(other.locator("#skill-admin-generation")).to_have_text("2")
    expect(other.locator("#skill-admin-current-revision")).to_have_text("No grant")
    assert updates[2] == {"operation": "revoke", "expected_generation": 1}
    send.press("Enter")
    expect(skill.get_by_role("status")).to_have_text("Skill access changed. Refresh skills and choose again.")
    assert len(call(base, TURNS, token=profile_token)) == 1
    events = call(base, "/api/skills/events", token=token)
    assert [(event["kind"], event["actor"]) for event in events] == [
        ("skill.drafted", "operator"), ("skill.published", "operator"),
        ("skill.granted", "operator"), ("skill.revoked", "reviewer"),
    ]
    reopen_from_catalog(page, base, tokens, token, reference)
    assert not failures and not probe
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
    for client in (page, peer, profile):
        client.close()


def main():
    with TemporaryDirectory(prefix="reddington-skill-admin-") as tmp, patch.dict(os.environ), sync_playwright() as api:
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = two_operator_auth(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        browser = api.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"), args=["--no-sandbox"],
        )
        for width, height in ((1440, 900), (390, 844)):
            with launch(test_binary(), root / f"studio-{width}.sqlite") as base:
                exercise(browser, base, tokens, width, height)
        browser.close()
    print("Studio skill administration smoke passed — keyboard, publication, grant fencing, revocation and paginated reopening.")


if __name__ == "__main__":
    main()
