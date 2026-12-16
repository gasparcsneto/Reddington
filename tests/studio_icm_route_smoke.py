"""Discover and use profile-scoped ICM routes in the actual Studio."""

import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from icm_context_routing_smoke import INPUT, route, set_policy
from identity_smoke import call, signin
from local_model_context_guard_smoke import FIXTURE_POLICY, configure
from profile_context_attachments_smoke import NOTE, SKILL_TEXT, fixture_peer, prepare
from profile_inference_smoke import ROUTE
from server_harness import launch, test_binary
from skills_api_smoke import revoke
from studio_mcp_workflow_smoke import sign_in
from studio_profile_context_smoke import choose_context_model


def exercise(page, base, tokens, trace, seen):
    post, errors = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda request: post.append(request.post_data_json)
            if request.method == "POST" and request.url.endswith("/model-turns") else None)

    alpha = sign_in(page, base, tokens, "alpha")
    choose_context_model(page)
    routes = page.get_by_role("combobox", name="Context route", exact=True, include_hidden=True)
    memory = page.get_by_label("Recall note by key")
    skill = page.get_by_role("region", name="Turn skill")
    result = page.get_by_label("Agent result")
    send = page.get_by_role("button", name="Send turn")
    receipt = page.locator("#agent-model-turn-state")
    before = len(trace)
    assert call(base, "/api/models", token=alpha)[1]["context_routes"] == [
        {"task": "resume", "content_budget_bytes": 8192, "uses_skill": True, "uses_memory": True}
    ]
    memory.fill("manual-note")
    routes.press("End")
    expect(routes).to_have_value("resume")
    expect(page.locator("#agent-context-route-summary")).to_have_text(
        "Pinned skill + Profile memory · Up to 8192 attachment bytes")
    expect(memory).to_be_hidden()
    expect(skill).to_be_hidden()
    assert not post and len(trace) == before

    page.get_by_label("Prompt", exact=True).fill(INPUT)
    send.press("Enter")
    expect(receipt).to_contain_text("Saved")
    expect(result).not_to_be_empty()
    expect(page.locator("#agent-context-route-recorded")).to_have_text("resume")
    byte_count = len(NOTE.encode()) + len(SKILL_TEXT.encode())
    expect(page.locator("#agent-context-route-bytes")).to_have_text(f"{byte_count} / 8192")
    key = post[0]["request_key"]
    assert post == [{"request_key": key, "input": INPUT, "context_route": "resume"}]
    envelope = json.loads(seen[-1])
    assert envelope["skill"]["text"] == SKILL_TEXT and envelope["memory"]["text"] == NOTE
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    routes.press("Home")
    expect(memory).to_have_value("manual-note")
    expect(skill).to_be_visible()
    routes.press("End")
    operator = signin(base, "operator", tokens["operator"])
    assert "context_routes" not in call(base, "/api/models", token=operator)[1]
    revoke(base, operator, 1)
    before = len(trace)
    send.press("Enter")
    expect(receipt).to_have_text("Turn was not admitted.")
    expect(page.locator("#agent-context-route-receipt")).to_be_hidden()
    assert len(trace) == before

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    beta = sign_in(page, base, tokens, "beta")
    assert "context_routes" not in call(base, "/api/models", token=beta)[1]
    choose_context_model(page)
    expect(page.locator("#agent-context-route-control")).to_be_hidden()
    call(base, ROUTE.replace("alpha", "beta") + "/" + key, token=beta, status=404)

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    choose_context_model(page)
    expect(routes).to_have_value("")
    page.get_by_label("Turn request key").fill(key)
    page.get_by_role("button", name="Check turn").press("Enter")
    expect(page.locator("#agent-context-route-bytes")).to_have_text(f"{byte_count} / 8192")
    assert len(post) == 2 and not errors
    return {"attachment_bytes": byte_count, "revocation_before_peer": True, "cross_profile_hidden": True}


def main():
    assert [name for _, name in socket.if_nameindex()] == ["lo"], "use an isolated loopback namespace"
    results = []
    with TemporaryDirectory(prefix="reddington-studio-icm-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        with fixture_peer() as (port, _, trace, seen), sync_playwright() as api:
            tokens = configure(root, port, FIXTURE_POLICY, profiles="alpha,beta")
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            for width, height in ((1440, 900), (390, 844)):
                set_policy(root, [])
                database = root / f"profile-{width}.sqlite"
                with launch(test_binary(), database) as base:
                    _, _, selection = prepare(base, tokens)
                set_policy(root, [route("resume", skill=selection, key="note")])
                with launch(test_binary(), database) as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    results.append({"viewport": [width, height], **exercise(page, base, tokens, trace, seen)})
                    page.close()
            browser.close()
        print(json.dumps({"simulated_provider": True, "successful_provider_turns": len(seen), "viewports": results}))


if __name__ == "__main__":
    main()
