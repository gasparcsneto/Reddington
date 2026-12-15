"""Exercise explicit shared-note selection and private receipts with the browser."""

import argparse
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import call
from llama_fixture import PIN, pinned_model
from local_model_context_guard_smoke import FIXTURE_POLICY, METHOD
from local_model_context_probe import server
from memory_sharing_api_smoke import ROUTE as GRANTS
from profile_context_attachments_smoke import fixture_peer
from profile_inference_smoke import observed
from server_harness import launch, test_binary
from shared_model_turn_smoke import NOTE, PROMPT, SHARED, prepare, setup
from studio_mcp_workflow_smoke import sign_in
from studio_profile_context_smoke import choose_context_model


def open_received(page):
    page.get_by_text("Shared memory", exact=True).press("Enter")
    expect(page.locator("#memory-share-status")).to_have_text("Shared memory refreshed.")


def exercise(page, base, tokens, *, hold=None):
    owner, _, _, _, grant = prepare(base, tokens)
    posts = []
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def trace(request):
        if request.method == "POST" and request.url.endswith("model-turns"):
            posts.append((request.url, request.post_data_json))

    page.on("request", trace)
    recipient = sign_in(page, base, tokens, "recipient")
    choose_context_model(page)
    open_received(page)
    use = page.get_by_role("button", name="Use private-key from alpha in local turn", exact=True)
    expect(use).to_have_count(1)
    expect(use).to_be_visible()
    expect(page.get_by_role("list", name="Received notes").get_by_role("listitem")).to_have_count(2)

    prompt = page.get_by_label("Prompt", exact=True)
    result = page.get_by_label("Agent result")
    state = page.locator("#agent-model-turn-state")
    key = page.get_by_label("Turn request key")
    kind = page.get_by_role("combobox", name="Receipt type")
    check = page.get_by_role("button", name="Check turn", exact=True)
    send = page.get_by_role("button", name="Send turn", exact=True)
    cancel = page.get_by_role("button", name="Cancel prompt", exact=True)
    provenance = page.get_by_label("Recorded shared memory provenance")
    selected = page.get_by_role("region", name="Shared note for next turn")
    private_memory = page.get_by_label("Recall note by key")
    private_memory.fill("private-context")
    use.press("Enter")
    expect(selected).to_contain_text("alpha / private-key")
    expect(prompt).to_be_focused()
    expect(private_memory).to_be_hidden()
    assert posts == []
    prompt.fill(PROMPT)
    send.press("Enter")
    expect(state).to_contain_text("Completed", timeout=25000)
    expect(provenance).to_be_visible()
    expect(provenance).to_contain_text(grant["revision"])
    expect(provenance).to_contain_text(grant["id"])
    expect(result).not_to_be_empty()
    expect(selected).to_be_hidden()
    expect(private_memory).to_have_value("private-context")
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
    recovered_key = key.input_value()
    assert posts == [(base + SHARED, {"request_key": recovered_key, "input": PROMPT, "grant_id": grant["id"]})]
    recorded = call(base, f"{SHARED}/{recovered_key}", token=recipient)
    assert recorded["completion"]["usage"]["prompt_tokens"] > 0
    assert NOTE not in json.dumps(recorded, ensure_ascii=False)

    recipient = sign_in(page, base, tokens, "recipient")
    choose_context_model(page)
    kind.press("End")
    expect(kind).to_have_value("shared")
    key.fill(recovered_key)
    check.press("Enter")
    expect(provenance).to_contain_text(grant["id"])
    expect(result).to_be_empty()
    assert len(posts) == 1

    open_received(page)
    use.press("Enter")
    prompt.fill("Write a detailed 400-word account of the reference in numbered paragraphs.")
    if hold is not None:
        hold["case"] = "hold"
    else:
        # Cancel as soon as the first live frame appears, before round trips from the test runner.
        result.evaluate("""node => {
            const observer = new MutationObserver(() => {
                if (!node.textContent) return;
                observer.disconnect();
                document.getElementById('agent-cancel').click();
            });
            observer.observe(node, { childList: true, characterData: true, subtree: true });
        }""")
    try:
        send.press("Enter")
        if hold is not None:
            expect(cancel).to_be_focused()
            expect(result).to_contain_text("Fixture response", timeout=15000)
            cancel.press("Enter")
        expect(state).to_have_text("Cancellation requested. Check the saved state.", timeout=15000)
        stopped = observed(base, recipient, key.input_value(), "cancelled", route=SHARED)
        assert stopped["reason"] == "disconnected" and stopped["completion"] is None
        check.press("Enter")
        expect(state).to_contain_text("Cancelled")
        expect(result).to_be_empty()
    finally:
        if hold is not None:
            hold["release"].set()
            hold["case"] = "valid"

    use.press("Enter")
    call(base, f"{GRANTS}/{grant['id']}", token=owner, method="DELETE", status=204)
    send.press("Enter")
    expect(state).to_have_text("Turn was not admitted.")
    expect(page.locator("#status")).to_have_text("Resource not found")
    assert len(posts) == 3 and all(url == base + SHARED for url, _ in posts)
    expect(result).to_be_empty()

    sign_in(page, base, tokens, "peer")
    choose_context_model(page)
    kind.press("End")
    key.fill(recovered_key)
    check.press("Enter")
    expect(page.locator("#status")).to_have_text("Resource not found")
    expect(provenance).to_be_hidden()
    assert not errors, errors
    return recorded["completion"]["usage"]


def run_pages(root, port, policy, browser, *, hold=None):
    samples = []
    for width, height in ((1440, 900), (390, 844)):
        if hold is not None:
            hold["release"].clear()
        tokens = setup(root, port, policy)
        database = root / f"studio-{width}.sqlite"
        with launch(test_binary(), database) as base:
            page = browser.new_page(viewport={"width": width, "height": height})
            samples.append({"viewport": [width, height], "usage": exercise(page, base, tokens, hold=hold)})
            page.context.close()
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--real", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-studio-shared-turn-") as scratch, patch.dict(os.environ), sync_playwright() as api:
        root = Path(scratch)
        browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
        if args.real:
            assert [name for _, name in socket.if_nameindex()] == ["lo"]
            evidence = Path(__file__).resolve().parents[1] / "docs/phase-1/evidence/local-model-context-guard.json"
            policy = json.loads(evidence.read_text())["policy"]
            program, weights = pinned_model(root)
            log = root / "peer.log"
            with server(program, weights, log, ["--alias", policy["model_alias"], "--no-context-shift"]) as port:
                cases = run_pages(root, port, policy, browser)
            assert log.read_text().count("POST /v1/chat/completions") == 4
            engine = "llama.cpp " + PIN["llama_cpp"]
        else:
            with fixture_peer() as (port, state, trace, _):
                cases = run_pages(root, port, FIXTURE_POLICY, browser, hold=state)
                assert trace.count(METHOD) == 4
            engine = "fixture"
        browser.close()
    print(json.dumps({"studio_shared_turn": "passed", "engine": engine, "cases": cases,
                      "revoked_selection": "refused", "cancelled_after_first_text": True,
                      "historical_receipt_without_text": True}))


if __name__ == "__main__":
    main()
