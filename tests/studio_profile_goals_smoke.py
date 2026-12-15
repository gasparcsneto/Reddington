"""Exercise private profile goals in the real Studio on two Chromium viewports."""

import argparse
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from profile_goals_api_smoke import ROOT
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]
TITLE = "Review onboarding"
CRITERIA = "Check all three records.\nConfirm the review with the profile owner."
PRIVATE = "Private archived criterion"

DELAY = """
(() => {
  const next = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await next(path, options);
    const kind = window.goalReadDelay && path.includes("/goals/archive/events") ? "Read"
      : window.goalLogoutDelay && path === "/api/session" && options.method === "DELETE" ? "Logout" : null;
    if (kind === null) return response;
    const saved = new Response(await response.text(), {status: response.status, headers: response.headers});
    await new Promise(resolve => {
      window["releaseGoal" + kind] = resolve;
      document.documentElement.dataset["heldGoal" + kind] = "true";
    });
    return saved;
  };
})();
"""


def create(base, token, key, title, criteria):
    return call(base, ROOT, token=token, method="POST", status=201,
                payload={"key": key, "definition": {"title": title, "criteria": criteria}})


def change(base, token, key, revision, command):
    return call(base, f"{ROOT}/{key}/commands", token=token, method="POST",
                payload={"expected_revision": revision, "change": {"command": command}})


def exercise(page, base, tokens, width, screenshots):
    page.add_init_script(DELAY)
    errors = []
    changes = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def trace(request):
        if request.method == "POST" and request.url.endswith("/commands"):
            changes.append(request.post_data_json)

    page.on("request", trace)
    sign_in(page, base, tokens, "operator")
    panel = page.locator("#profile-goals")
    expect(panel).to_be_hidden()
    token = sign_in(page, base, tokens, "alpha")
    create(base, token, "archive", "Archive goal", PRIVATE)
    for index in range(10):
        create(base, token, f"seed-{index:02}", f"Seed {index:02}", "Review.")
    goal = panel.get_by_role("heading", level=2)
    button = lambda name: panel.get_by_role("button", name=name, exact=True)
    status = panel.get_by_role("status")

    panel.get_by_text("Profile goals", exact=True).press("Enter")
    expect(button("Archive goal · Draft")).to_be_visible()
    button("Next goals").press("Enter")
    expect(button("Seed 09 · Draft")).to_be_visible()
    button("Previous goals").press("Enter")
    expect(button("Archive goal · Draft")).to_be_visible()
    panel.get_by_text("New goal", exact=True).press("Enter")
    panel.get_by_label("Goal key", exact=True).fill("goal")
    panel.get_by_label("Goal title", exact=True).fill(TITLE)
    panel.get_by_label("Completion criteria", exact=True).fill(CRITERIA)
    button("Create goal").press("Enter")
    expect(goal).to_have_text(TITLE)
    expect(goal).to_be_focused()
    expect(panel.locator("#goal-meta")).to_have_text("Draft · Revision 1 · goal")

    button("Activate goal").press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Active · Revision 2 · goal")
    button("Pause goal").press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Paused · Revision 3 · goal")
    button("Edit definition").press("Enter")
    updated_title = panel.get_by_label("Updated title", exact=True)
    expect(updated_title).to_be_focused()
    updated_title.fill(TITLE + " revised")
    button("Save definition").press("Enter")
    expect(goal).to_have_text(TITLE + " revised")
    expect(panel.locator("#goal-meta")).to_have_text("Paused · Revision 4 · goal")
    button("Activate goal").press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Active · Revision 5 · goal")

    before = len(changes)
    button("Review completion").press("Enter")
    complete = button("Complete goal")
    expect(complete).to_be_focused()
    review = panel.get_by_role("region", name="Confirm completion")
    expect(review).to_contain_text("Revision 5")
    expect(review).to_contain_text("Check all three records.")
    assert len(changes) == before
    if screenshots:
        panel.locator("#goal-detail").screenshot(path=screenshots / f"goals-review-{width}.png")
    change(base, token, "goal", 5, "pause")
    complete.press("Enter")
    expect(status).to_have_text("Goal changed. Review the latest revision before trying again.")
    expect(panel.locator("#goal-meta")).to_have_text("Paused · Revision 6 · goal")
    expect(review).to_be_hidden()
    assert changes[-1] == {"expected_revision": 5, "change": {"command": "complete", "confirmed": True}}

    # Grow a real event stream beyond the Studio page size.
    for revision, action in ((6, "activate"), (7, "pause"), (8, "activate"), (9, "pause")):
        change(base, token, "goal", revision, action)
    button("Refresh goals").press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Paused · Revision 10 · goal")
    button("Activate goal").press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Active · Revision 11 · goal")
    button("Review completion").press("Enter")
    button("Back to goal").press("Enter")
    expect(button("Review completion")).to_be_focused()
    button("Review completion").press("Enter")
    complete.press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Completed · Revision 12 · goal")
    expect(button("Activate goal")).to_be_hidden()
    panel.get_by_text("Goal history", exact=True).press("Enter")
    button("Next events").press("Enter")
    expect(panel.get_by_role("list", name="Goal events")).to_contain_text("Revision 12 · Completed")
    button("Previous events").press("Enter")
    expect(panel.get_by_role("list", name="Goal events")).to_contain_text("Revision 1 · Created")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    if screenshots:
        panel.locator("#goal-detail").screenshot(path=screenshots / f"goals-history-{width}.png")

    button("Seed 00 · Draft").press("Enter")
    expect(goal).to_have_text("Seed 00")
    button("Review cancellation").press("Enter")
    expect(button("Cancel goal")).to_be_focused()
    button("Cancel goal").press("Enter")
    expect(panel.locator("#goal-meta")).to_have_text("Cancelled · Revision 2 · seed-00")

    page.evaluate("window.goalReadDelay = window.goalLogoutDelay = true")
    button("Archive goal · Draft").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-goal-read", "true")
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.locator("html")).to_have_attribute("data-held-goal-logout", "true")
    page.evaluate("async () => { window.releaseGoalRead(); await new Promise(resolve => setTimeout(resolve, 0)) }")
    expect(panel).to_be_hidden()
    assert PRIVATE not in panel.text_content()
    page.evaluate("window.releaseGoalLogout()")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "beta")
    panel.get_by_text("Profile goals", exact=True).press("Enter")
    expect(status).to_have_text("No goals on this page.")
    assert PRIVATE not in panel.text_content()
    assert not errors, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="reddington-studio-goals-") as directory, patch.dict(os.environ), sync_playwright() as api:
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
        print(json.dumps({"studio_goals": "passed", "chromium": chromium.version, "viewports": VIEWPORTS,
                          "checks": ["profile_scope", "keyboard", "creation", "revision_conflict",
                                     "explicit_completion", "explicit_cancellation", "list_pagination",
                                     "event_pagination", "late_response_on_signout", "no_horizontal_overflow"]}))
        chromium.close()


if __name__ == "__main__":
    main()
