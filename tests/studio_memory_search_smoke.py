"""Exercise Studio memory discovery using Chromium and the real search API."""

from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in


TERM = "café %_"
HELD_TERM = "hold this response"
DELAY = """
(() => {
    const fetchNow = window.fetch.bind(window);
    window.fetch = async (path, options) => {
        const response = await fetchNow(path, options);
        if (path === '/api/memory-search/alpha' && JSON.parse(options.body).query === 'hold this response') {
            // Hold an already-read real response so a late success can arrive even after abort.
            const buffered = new Response(await response.text(), {status: response.status, headers: response.headers});
            await new Promise(resolve => {
                window.releaseMemorySearch = resolve;
                document.documentElement.dataset.memorySearchHeld = 'true';
            });
            return buffered;
        }
        return response;
    };
})();
"""


def seed(base, token):
    deadline = (datetime.now(timezone.utc) + timedelta(days=1)).replace(microsecond=123000)
    expires_ms = int(deadline.timestamp() * 1000)
    for index in range(12):
        payload = {"value": f"{TERM} private note {index:02}"}
        if index == 0:
            payload["retention"] = {"mode": "until", "expires_ms": expires_ms}
        call(base, f"/api/memory/alpha/note{index:02}", token=token, method="PUT", payload=payload)
    for profile in ("alpha", "beta"):
        call(base, f"/api/memory/{profile}/{profile}-held", token=token, method="PUT", payload={"value": HELD_TERM})
    return deadline.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def release_late_response(page):
    # Yield a turn so the search consumer has processed the delivered response.
    page.evaluate("""async () => {
        const release = window.releaseMemorySearch;
        window.releaseMemorySearch = null;
        delete document.documentElement.dataset.memorySearchHeld;
        release();
        await new Promise(resolve => setTimeout(resolve, 0));
    }""")


def exercise(page, base, tokens):
    failures = []
    posts = []
    retrieves = []
    page.on("pageerror", lambda error: failures.append(str(error)))

    def trace(request):
        if request.method == "POST" and "/api/memory-search/" in request.url:
            posts.append((request.url, request.post_data_json))
        if request.method == "GET" and "/api/memory/" in request.url:
            retrieves.append(request.url)

    page.on("request", trace)
    page.add_init_script(DELAY)
    operator = sign_in(page, base, tokens, "operator")
    deadline = seed(base, operator)
    section = page.get_by_text("Local agent", exact=True)
    section.press("Enter")
    profile = page.get_by_label("Profile", exact=True)
    profile.fill("alpha")
    query = page.get_by_label("Search notes", exact=True)
    results = page.get_by_role("list", name="Matching notes")
    status = page.locator("#memory-search-status")
    value = page.get_by_label("Memory value")
    more = page.get_by_role("button", name="More results")
    expect(page.locator("#memory-scope")).to_have_text("Profile alpha · Memory —")

    query.fill(TERM)
    query.press("Enter")
    first = results.get_by_role("button", name="note00", exact=True)
    expect(first).to_be_focused()
    expect(results.get_by_role("listitem")).to_have_count(10)
    expect(results.locator(f'time[datetime="{deadline}"]')).to_be_visible()
    expect(results).not_to_contain_text("private note")
    expect(value).to_have_value("")
    assert posts[-1] == (base + "/api/memory-search/alpha", {"query": TERM})
    assert retrieves == []

    more.press("Enter")
    chosen = results.get_by_role("button", name="note10", exact=True)
    expect(chosen).to_be_focused()
    expect(results.get_by_role("listitem")).to_have_count(12)
    expect(more).to_be_hidden()
    assert posts[-1][1] == {"query": TERM, "after": "note09"}
    assert retrieves == []
    chosen.press("Enter")
    expect(value).to_have_value(f"{TERM} private note 10")
    expect(page.locator("#memory-scope")).to_have_text("Profile alpha · Memory note10")
    assert retrieves == [base + "/api/memory/alpha/note10"]
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    query.fill(HELD_TERM)
    query.press("Enter")
    expect(page.locator("html")).to_have_attribute("data-memory-search-held", "true")
    query.fill("absent")
    expect(results).to_be_hidden()
    query.press("Enter")
    expect(status).to_have_text("No matching notes.")
    release_late_response(page)
    expect(status).to_have_text("No matching notes.")
    expect(results).to_be_hidden()

    query.fill(HELD_TERM)
    query.press("Enter")
    expect(page.locator("html")).to_have_attribute("data-memory-search-held", "true")
    profile.fill("beta")
    expect(query).to_have_value("")
    expect(value).to_have_value("")
    expect(results).to_be_hidden()
    query.fill(HELD_TERM)
    query.press("Enter")
    expect(results.get_by_role("button", name="beta-held", exact=True)).to_be_focused()
    release_late_response(page)
    expect(results.get_by_role("button")).to_have_count(1)
    expect(results).not_to_contain_text("alpha-held")
    assert not failures, failures

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    section.press("Enter")
    expect(profile).to_have_value("alpha")
    expect(profile).to_be_disabled()
    query.fill(TERM)
    query.press("Enter")
    expect(first).to_be_focused()
    assert posts[-1][0].endswith("/alpha")


def main():
    viewports = [(1440, 900), (390, 844)]
    with TemporaryDirectory(prefix="reddington-studio-search-") as tmp, sync_playwright() as api:
        root = Path(tmp)
        tokens = auth_file(root / "auth.json")
        browser = api.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
            args=["--no-sandbox"],
        )
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(root / "auth.json")}):
            for width, height in viewports:
                with launch(test_binary(), root / f"studio-{width}.sqlite", worker_mode="external") as base:
                    page = browser.new_page(viewport={"width": width, "height": height}, timezone_id="America/Sao_Paulo")
                    exercise(page, base, tokens)
                    page.context.close()
        with patch.dict(os.environ):
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
            with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
                page = browser.new_page()
                page.goto(base)
                page.get_by_text("Local agent", exact=True).press("Enter")
                expect(page.get_by_label("Search notes", exact=True)).to_be_hidden()
                expect(page.get_by_role("button", name="Load memory")).to_be_visible()
                page.context.close()
        browser.close()
    print(json.dumps({"viewports": viewports, "result": "passed", "delayed_real_responses": True, "legacy": "passed"}))


if __name__ == "__main__":
    main()
