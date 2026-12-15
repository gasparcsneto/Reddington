"""Exercise literal skill review and explicit turn selection in Chromium."""

import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from skills_api_smoke import DRAFTS, FIXTURE, PUBLICATIONS, grant, raw, revoke
from studio_mcp_workflow_smoke import sign_in

TURNS = "/api/agents/alpha/session-1/turns"
MARKDOWN = "# Notes\n\n<strong>Literal skill markup</strong>\n\n[Review source](/skill-preview-source)\n"


def exercise(page, base, tokens):
    operator = signin(base, "operator", tokens["operator"])
    package = json.loads(FIXTURE)
    package["markdown"] = MARKDOWN
    reference = raw(base, DRAFTS + "0", json.dumps(package).encode(), token=operator, status=201)
    call(base, PUBLICATIONS, token=operator, method="POST", payload=reference, status=201)
    grant(base, operator, reference, 0)
    posts, external_reads, failures = [], [], []

    def trace(request):
        if request.method == "POST" and request.url.endswith(TURNS):
            posts.append(request.post_data_json)
        if request.url.endswith("/skill-preview-source"):
            external_reads.append(request.url)

    page.on("request", trace)
    page.on("pageerror", lambda error: failures.append(str(error)))
    profile = sign_in(page, base, tokens, "alpha")
    page.get_by_text("Local agent", exact=True).press("Enter")
    panel = page.get_by_role("region", name="Turn skill")
    choice = panel.get_by_role("combobox", name="Skill", exact=True)
    review = panel.get_by_role("button", name="Review skill")
    use = panel.get_by_role("button", name="Use reviewed skill")
    markdown = panel.get_by_label("Skill Markdown")
    status = panel.get_by_role("status")
    send = page.get_by_role("button", name="Send turn", exact=True)
    receipt = page.locator("#agent-skill-receipt")
    expect(panel).to_be_visible()
    expect(choice).to_have_value("")
    expect(choice.locator("option")).to_have_count(2)
    expect(send).to_be_enabled()

    choice.press("End")
    expect(choice).to_have_value(reference["skill_id"])
    expect(send).to_be_disabled()
    review.press("Enter")
    expect(markdown).to_be_visible()
    expect(markdown).to_be_focused()
    assert markdown.text_content() == MARKDOWN
    assert not markdown.locator("strong, a").count()
    assert not external_reads and not posts
    expect(panel.locator("#agent-skill-digest")).to_have_text(reference["package_sha256"])
    expect(send).to_be_disabled()
    page.keyboard.press("Tab")
    expect(use).to_be_focused()
    page.keyboard.press("Enter")
    expect(page.get_by_label("Prompt", exact=True)).to_be_focused()
    expect(send).to_be_enabled()

    page.get_by_label("Prompt", exact=True).fill("Record the reviewed skill context")
    send.press("Enter")
    expect(receipt).to_be_visible()
    expect(receipt).to_contain_text(f'{reference["skill_id"]} · Revision 1 · Grant 1')
    expect(receipt).to_contain_text(reference["package_sha256"])
    assert posts[0]["skill"] == {"reference": reference, "generation": 1}
    assert "markdown" not in json.dumps(posts[0])
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    captures = os.environ.get("REDDINGTON_TEST_SCREENSHOT_DIR")
    if captures:
        page.locator(".agent-panel").filter(has_text="Local agent").first.screenshot(
            path=str(Path(captures) / f"skill-turn-{page.viewport_size['width']}.png"),
        )

    # Reconnecting an identical revision advances generation and invalidates the preview.
    revoke(base, operator, 1)
    grant(base, operator, reference, 2)
    send.press("Enter")
    expect(status).to_have_text("Skill access changed. Refresh skills and choose again.")
    expect(markdown).to_be_hidden()
    expect(send).to_be_disabled()
    assert len(posts) == 2 and posts[1]["skill"]["generation"] == 1
    assert len(call(base, TURNS, token=profile)) == 1

    panel.get_by_role("button", name="Refresh skills").press("Enter")
    expect(choice).to_have_value("?")
    expect(choice).to_be_focused()
    expect(send).to_be_disabled()
    choice.press("End")
    expect(choice).to_have_value(reference["skill_id"])
    review.press("Enter")
    expect(markdown).to_be_focused()
    page.keyboard.press("Tab")
    expect(use).to_be_focused()
    page.keyboard.press("Enter")
    send.press("Enter")
    expect(receipt).to_contain_text("Grant 3")
    assert posts[2]["skill"] == {"reference": reference, "generation": 3}

    # Going back to a plain turn is a separate choice and removes old receipt details.
    choice.press("Home")
    expect(choice).to_have_value("")
    expect(send).to_be_enabled()
    send.press("Enter")
    expect(receipt).to_be_hidden()
    assert "skill" not in posts[3]
    assert len(call(base, TURNS, token=profile)) == 3
    assert not failures

    sign_in(page, base, tokens, "operator")
    page.get_by_text("Local agent", exact=True).press("Enter")
    expect(panel).to_be_hidden()


def main():
    with TemporaryDirectory(prefix="reddington-studio-skill-") as tmp, patch.dict(os.environ), sync_playwright() as api:
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        browser = api.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"), args=["--no-sandbox"],
        )
        for width, height in ((1440, 900), (390, 844)):
            with launch(test_binary(), root / f"studio-{width}.sqlite") as base:
                page = browser.new_page(viewport={"width": width, "height": height})
                exercise(page, base, tokens)
                page.close()
        browser.close()
    print("Studio skill turn smoke passed — desktop, smartphone, keyboard review, provenance and explicit re-selection.")


if __name__ == "__main__":
    main()
