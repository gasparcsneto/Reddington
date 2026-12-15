"""Exercise profile memory retention through Chromium and the real HTTP API."""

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


def exercise(page, base, tokens):
    path = "/api/memory/alpha/note"
    errors = []
    writes = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def trace(request):
        if request.method == "PUT" and "/api/memory/" in request.url:
            writes.append(request.post_data_json)

    page.on("request", trace)
    token = sign_in(page, base, tokens, "alpha")
    section = page.get_by_text("Local agent", exact=True)
    section.press("Enter")
    profile = page.get_by_label("Profile", exact=True)
    expect(profile).to_have_value("alpha")
    expect(profile).to_be_disabled()
    call(base, path, token=token, method="PUT", payload={"value": "original"})

    key = page.get_by_label("Memory key")
    load = page.get_by_role("button", name="Load memory")
    save = page.get_by_role("button", name="Save memory")
    value = page.get_by_label("Memory value")
    retention = page.get_by_label("Retention", exact=True)
    expiry = page.get_by_label("Expiry (UTC)", exact=True)
    recorded = page.locator("#memory-stored-expiry")
    scope = page.locator("#memory-scope")
    status = page.locator("#status")

    key.fill("note")
    expect(scope).to_have_text("Profile alpha · Memory note")
    key.press("Tab")
    expect(load).to_be_focused()
    load.press("Enter")
    expect(value).to_have_value("original")
    expect(page.get_by_text("Until deleted", exact=True)).to_be_visible()
    expect(retention).to_be_visible()
    retention.press("Home")
    retention.press("ArrowDown")
    expect(expiry).to_be_visible()
    save.press("Enter")
    expect(status).to_have_text("Enter an expiry date and time in UTC.")
    assert not writes

    tomorrow = (datetime.now(timezone.utc) + timedelta(days=1)).replace(microsecond=123000)
    iso = tomorrow.isoformat(timespec="milliseconds").replace("+00:00", "Z")
    expires = int(tomorrow.timestamp() * 1000)
    expiry.fill(iso[:-1])
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
    # Chromium gives each native date/time segment a keyboard stop.
    for _ in range(12):
        page.keyboard.press("Tab")
        if save.evaluate("button => button === document.activeElement"):
            break
    expect(save).to_be_focused()
    save.press("Enter")
    expect(recorded).to_have_attribute("datetime", iso)
    assert call(base, path, token=token)["expires_ms"] == expires
    assert writes[-1]["retention"] == {"mode": "until", "expires_ms": expires}

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_label("Access token")).to_be_visible()
    token = sign_in(page, base, tokens, "alpha")
    section.press("Enter")
    key.fill("note")
    load.press("Enter")
    expect(expiry).to_have_value(iso[:-1])
    value.fill("edited across sessions")
    save.press("Enter")
    expect(status).to_have_text("Saved memory note.")
    assert call(base, path, token=token)["expires_ms"] == expires

    key.fill("missing")
    expect(value).to_have_value("")
    expect(recorded).to_be_hidden()
    load.press("Enter")
    expect(status).to_have_text("No active memory missing for profile alpha.")
    key.fill("note")
    load.press("Enter")
    expect(value).to_have_value("edited across sessions")
    retention.press("End")
    expect(retention).to_have_value("until_deleted")
    expect(expiry).to_be_hidden()
    retention.press("Tab")
    expect(save).to_be_focused()
    save.press("Enter")
    expect(page.get_by_text("Until deleted", exact=True)).to_be_visible()
    response = call(base, path, token=token)
    assert response.get("expires_ms") is None
    assert response["value"] == "edited across sessions"
    assert writes[-1]["retention"] == {"mode": "until_deleted"}

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_label("Access token")).to_be_visible()
    operator = sign_in(page, base, tokens, "operator")
    section.press("Enter")
    call(base, "/api/memory/beta/note", token=operator, method="PUT", payload={"value": "beta only"})
    profile.fill("alpha")
    key.fill("note")
    load.press("Enter")
    expect(value).to_have_value("edited across sessions")
    profile.fill("beta")
    expect(scope).to_have_text("Profile beta · Memory note")
    expect(value).to_have_value("")
    load.press("Enter")
    expect(value).to_have_value("beta only")
    assert not errors, errors


def main():
    viewports = [(1440, 900), (390, 844)]
    zone = "America/Sao_Paulo"
    with TemporaryDirectory(prefix="reddington-studio-memory-") as tmp, sync_playwright() as api:
        root = Path(tmp)
        tokens = auth_file(root / "auth.json")
        browser = api.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
            args=["--no-sandbox"],
        )
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(root / "auth.json")}):
            for width, height in viewports:
                with launch(test_binary(), root / f"studio-{width}.sqlite", worker_mode="external") as base:
                    page = browser.new_page(viewport={"width": width, "height": height}, timezone_id=zone)
                    exercise(page, base, tokens)
                    page.context.close()
        browser.close()
    print(json.dumps({"viewports": viewports, "timezone": zone, "result": "passed"}))


if __name__ == "__main__":
    main()
