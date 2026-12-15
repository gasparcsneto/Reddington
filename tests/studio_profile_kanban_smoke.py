"""Exercise the authenticated Studio Kanban with Chromium and real loopback HTTP."""

import argparse
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file
from profile_kanban_api_smoke import ROOT, board, change
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]
PRIVATE = "Archived private title"
TITLE = "Deliver onboarding"
DETAIL = ROOT + "/daily"

DELAY = """
(() => {
  const next = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await next(path, options);
    const kind = window.kanbanReadDelay && path.includes("/kanban/boards/archive?")
      ? "Read" : window.kanbanLogoutDelay && path === "/api/session" && options.method === "DELETE" ? "Logout" : null;
    if (kind === null) return response;
    const saved = new Response(await response.text(), {status: response.status, headers: response.headers});
    await new Promise(resolve => {
      window["releaseKanban" + kind] = resolve;
      document.documentElement.dataset["heldKanban" + kind] = "true";
    });
    return saved;
  };
})();
"""


def exercise(page, base, tokens, width, screenshots):
    page.add_init_script(DELAY)
    errors = []
    commands = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def observe(request):
        if request.method == "POST" and request.url.endswith("/commands"):
            commands.append(request.post_data_json)

    page.on("request", observe)
    sign_in(page, base, tokens, "operator")
    panel = page.locator("#profile-kanban")
    expect(panel).to_be_hidden()
    owner = sign_in(page, base, tokens, "alpha")
    board(base, owner, "archive", "Archive board")
    change(base, owner, ROOT + "/archive", 1, "private", "create_card", title=PRIVATE)
    for index in range(10):
        board(base, owner, f"ref-{index:02}", f"Reference {index:02}")

    button = lambda label: panel.get_by_role("button", name=label, exact=True)
    status = panel.get_by_role("status")
    heading = panel.locator("#kanban-heading")
    revision = panel.locator("#kanban-revision")
    selected = panel.locator("#kanban-selected-title")

    panel.get_by_text("Kanban boards", exact=True).press("Enter")
    expect(button("Archive board")).to_be_visible()
    button("Next boards").press("Enter")
    expect(button("Reference 09")).to_be_visible()
    button("Previous boards").press("Enter")
    expect(button("Archive board")).to_be_visible()
    panel.get_by_text("New board", exact=True).press("Enter")
    panel.get_by_label("Board key", exact=True).fill("daily")
    panel.get_by_label("Board title", exact=True).fill(TITLE)
    button("Create board").press("Enter")
    expect(heading).to_have_text(TITLE)
    expect(heading).to_be_focused()

    for key, title, expected in (("prepare", "Prepare inputs", 2), ("review", "Review totals", 3)):
        panel.get_by_text("New card", exact=True).press("Enter")
        panel.get_by_label("Card key", exact=True).fill(key)
        panel.get_by_label("Card title", exact=True).fill(title)
        button("Create card").press("Enter")
        expect(selected).to_have_text(title)
        expect(selected).to_be_focused()
        expect(revision).to_have_text(f"Revision {expected} · daily")

    prerequisite = panel.get_by_label("Prerequisite card", exact=True)
    prerequisite.press("End")
    expect(prerequisite).to_have_value("prepare")
    button("Add prerequisite").press("Enter")
    expect(revision).to_have_text("Revision 4 · daily")
    expect(button("Start card")).to_be_disabled()
    expect(panel.get_by_role("region", name="To do")).to_contain_text("Blocked")
    expect(panel.get_by_role("list", name="Linked prerequisites")).to_contain_text("Prepare inputs")
    if screenshots:
        panel.locator("#kanban-board").screenshot(path=screenshots / f"kanban-blocked-{width}.png")

    button("Prepare inputs").press("Enter")
    prerequisite.press("End")
    expect(prerequisite).to_have_value("review")
    button("Add prerequisite").press("Enter")
    expect(status).to_contain_text("cycle")
    expect(revision).to_have_text("Revision 4 · daily")

    button("Rename card").press("Enter")
    renamed = panel.get_by_label("Updated card title", exact=True)
    expect(renamed).to_be_focused()
    renamed.fill("Inputs prepared")
    button("Save title").press("Enter")
    expect(selected).to_have_text("Inputs prepared")
    expect(revision).to_have_text("Revision 5 · daily")
    change(base, owner, DETAIL, 5, "prepare", "start")
    button("Start card").press("Enter")
    expect(status).to_have_text("Board changed. Review the latest revision before trying again.")
    expect(revision).to_have_text("Revision 6 · daily")
    expect(panel.get_by_role("region", name="In progress")).to_contain_text("Inputs prepared")

    before = len(commands)
    button("Review card completion").press("Enter")
    expect(button("Complete card")).to_be_focused()
    expect(panel.get_by_role("region", name="Confirm card completion")).to_contain_text("Revision 6")
    assert len(commands) == before
    button("Back to card").press("Enter")
    expect(button("Review card completion")).to_be_focused()
    button("Review card completion").press("Enter")
    button("Complete card").press("Enter")
    expect(panel.get_by_role("region", name="Done")).to_contain_text("Inputs prepared")
    assert commands[-1] == {"expected_revision": 6, "card": "prepare",
                            "change": {"command": "complete", "confirmed": True}}

    button("Review totals").press("Enter")
    expect(button("Start card")).to_be_enabled()
    button("Start card").press("Enter")
    expect(revision).to_have_text("Revision 8 · daily")
    button("Pause card").press("Enter")
    expect(revision).to_have_text("Revision 9 · daily")
    button("Remove prerequisite Inputs prepared").press("Enter")
    expect(revision).to_have_text("Revision 10 · daily")
    button("Review card cancellation").press("Enter")
    expect(button("Cancel card")).to_be_focused()
    button("Cancel card").press("Enter")
    expect(panel.get_by_role("region", name="Cancelled")).to_contain_text("Review totals")
    expect(revision).to_have_text("Revision 11 · daily")

    panel.get_by_text("Board history", exact=True).press("Enter")
    history = panel.get_by_role("list", name="Kanban events")
    button("Next Kanban events").press("Enter")
    expect(history).to_contain_text("Revision 11 · Card cancelled")
    button("Previous Kanban events").press("Enter")
    expect(history).to_contain_text("Revision 1 · Board created")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        panel.locator("#kanban-board").screenshot(path=screenshots / f"kanban-result-{width}.png")

    page.evaluate("window.kanbanReadDelay = window.kanbanLogoutDelay = true")
    button("Archive board").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-kanban-read", "true")
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-kanban-logout", "true")
    page.evaluate("async () => { window.releaseKanbanRead(); await new Promise(resolve => setTimeout(resolve, 0)) }")
    expect(panel).to_be_hidden()
    assert PRIVATE not in panel.text_content()
    page.evaluate("window.releaseKanbanLogout()")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "beta")
    panel.get_by_text("Kanban boards", exact=True).press("Enter")
    expect(status).to_have_text("No Kanban boards on this page.")
    assert PRIVATE not in panel.text_content()
    assert not errors, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="reddington-studio-kanban-") as directory, patch.dict(os.environ), sync_playwright() as api:
        root = Path(directory)
        authority = root / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        chromium = api.chromium.launch(executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
                                      args=["--no-sandbox"])
        for width, height in VIEWPORTS:
            with launch(test_binary(), root / f"{width}.sqlite", worker_mode="external") as base:
                page = chromium.new_page(viewport={"width": width, "height": height})
                exercise(page, base, tokens, width, args.screenshots)
                page.context.close()
        print(json.dumps({"studio_kanban": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["profile_scope", "keyboard", "board_and_card_creation",
                                     "prerequisite_changes", "cycle_rejection", "revision_conflict",
                                     "explicit_terminal_commands", "board_and_history_pagination",
                                     "late_response_on_signout", "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
