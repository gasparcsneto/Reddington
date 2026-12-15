"""Verify Studio context review and receipt recovery with a local GGUF."""

from datetime import datetime, timezone
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import call
from llama_fixture import PIN, pinned_model
from local_model_context_guard_smoke import configure
from local_model_context_probe import server
from profile_context_attachments_smoke import NOTE, prepare
from server_harness import launch, test_binary
from skills_api_smoke import grant, revoke
from studio_mcp_workflow_smoke import sign_in

ROUTE = "/api/agents/alpha/session-1/model-turns"
MARKDOWN = "# Notes\n<strong>Literal sample</strong> and [source](/studio-context-sentinel).\n"
PROMPT = "Give one short reply guided by the reviewed reference."


def choose_context_model(page):
    page.get_by_text("Local agent", exact=True).press("Enter")
    provider = page.get_by_role("combobox", name="Provider")
    expect(provider.locator('option[value="llama-local"]')).to_have_count(1)
    provider.press("End")
    expect(provider).to_have_value("llama-local")
    expect(page.get_by_role("region", name="Turn skill")).to_be_visible()
    expect(page.get_by_label("Recall note by key")).to_be_enabled()
    expect(page.get_by_label("Pure tool")).to_be_disabled()


def check_receipt(page, receipt):
    selected = receipt["context"]["skill"]
    memory = receipt["context"]["memory"]
    expect(page.locator("#agent-skill-recorded")).to_have_text(
        f'{selected["reference"]["skill_id"]} · Revision {selected["reference"]["revision"]}'
        f' · Grant {selected["generation"]}'
    )
    expect(page.locator("#agent-skill-recorded-digest")).to_have_text(selected["reference"]["package_sha256"])
    expect(page.locator("#agent-memory-recorded")).to_have_text(memory["key"])
    stamped = datetime.fromtimestamp(memory["updated_ms"] / 1000, tz=timezone.utc)
    expect(page.locator("#agent-memory-recorded-time")).to_have_attribute(
        "datetime", stamped.isoformat(timespec="milliseconds").replace("+00:00", "Z")
    )


def exercise(page, base, tokens, width, height):
    operator, _, selection = prepare(base, tokens, markdown=MARKDOWN)
    prompts, probe, failures = [], [], []

    def trace(request):
        if request.method == "POST" and request.url.endswith("/model-turns"):
            prompts.append(request.post_data_json)
        if request.url.endswith("/studio-context-sentinel"):
            probe.append(request.url)

    page.on("request", trace)
    page.on("pageerror", lambda error: failures.append(str(error)))
    alpha = sign_in(page, base, tokens, "alpha")
    choose_context_model(page)
    panel = page.get_by_role("region", name="Turn skill")
    choice = panel.get_by_role("combobox", name="Skill", exact=True)
    preview = panel.get_by_label("Skill Markdown")
    use = panel.get_by_role("button", name="Use reviewed skill")
    send = page.get_by_role("button", name="Send turn")
    status = page.locator("#status")
    receipt_state = page.locator("#agent-model-turn-state")
    key_field = page.get_by_label("Turn request key")
    memory = page.get_by_label("Recall note by key")
    result = page.get_by_label("Agent result")

    memory.fill("note")
    expect(choice.locator("option")).to_have_count(2)
    choice.press("End")
    expect(send).to_be_disabled()
    panel.get_by_role("button", name="Review skill").press("Enter")
    expect(preview).to_be_focused()
    assert preview.text_content() == MARKDOWN
    assert not preview.locator("a, strong").count() and not probe and not prompts
    expect(panel.locator("#agent-skill-digest")).to_have_text(selection["reference"]["package_sha256"])
    expect(send).to_be_disabled()
    page.keyboard.press("Tab")
    expect(use).to_be_focused()
    page.keyboard.press("Enter")
    expect(page.get_by_label("Prompt", exact=True)).to_be_focused()
    page.get_by_label("Prompt", exact=True).fill(PROMPT)
    send.press("Enter")
    expect(receipt_state).to_contain_text("Saved", timeout=25000)
    expect(page.locator("#agent-memory-receipt")).to_be_visible()
    saved_key = key_field.input_value()
    receipt = call(base, ROUTE + "/" + saved_key, token=alpha)
    assert receipt["context"]["skill"] == selection and receipt["context"]["memory"]["key"] == "note"
    assert prompts == [{"request_key": saved_key, "input": PROMPT, "recall_key": "note", "skill": selection}]
    assert NOTE not in json.dumps(prompts, ensure_ascii=False)
    check_receipt(page, receipt)
    expect(result).to_contain_text(receipt["result"]["text"].strip())
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    revoke(base, operator, 1)
    grant(base, operator, selection["reference"], 2)
    send.press("Enter")
    expect(panel.get_by_role("status")).to_have_text("Skill access changed. Refresh skills and choose again.")
    expect(send).to_be_disabled()
    expect(preview).to_be_hidden()
    expect(receipt_state).to_have_text("Turn was not admitted.")
    expect(key_field).to_have_value("")
    assert prompts[1]["skill"]["generation"] == 1
    assert call(base, ROUTE + "/" + prompts[1]["request_key"], token=alpha, status=404)["error"] == "not_found"
    assert call(base, ROUTE + "/" + saved_key, token=alpha) == receipt

    panel.get_by_role("button", name="Refresh skills").press("Enter")
    expect(choice).to_be_focused()
    expect(choice).to_have_value("?")
    choice.press("Home")
    expect(choice).to_have_value("")
    call(base, "/api/memory/alpha/large", token=alpha, method="PUT", payload={"value": " a" * 800})
    memory.fill("large")
    send.press("Enter")
    expect(status).to_have_text("Prompt exceeds the local model context budget", timeout=15000)
    expect(receipt_state).to_contain_text("Failed")
    expect(result).to_be_empty()
    failed = call(base, ROUTE + "/" + prompts[2]["request_key"], token=alpha)
    assert failed["reason"] == "context_limit" and failed["result"] is None
    assert failed["context"]["memory"]["key"] == "large"
    assert "skill" not in prompts[2] and prompts[2]["recall_key"] == "large"

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    choose_context_model(page)
    key_field.fill(saved_key)
    page.get_by_role("button", name="Check turn").press("Enter")
    expect(receipt_state).to_have_text(f"Turn #{receipt['id']} · Saved")
    check_receipt(page, receipt)
    assert len(prompts) == 3 and not probe and not failures
    return {
        "viewport": [width, height],
        "literal_keyboard_skill_review": True,
        "memory_and_skill_provenance_after_new_login": True,
        "stale_generation_refused": True,
        "context_limit_refused": True,
        "provider_usage": receipt["result"]["usage"],
    }


def main():
    names = [name for _, name in socket.if_nameindex()]
    assert names == ["lo"], "run in a namespace with only loopback"
    evidence = Path(__file__).resolve().parents[1] / "docs/phase-1/evidence/local-model-context-guard.json"
    policy = json.loads(evidence.read_text())["policy"]
    with TemporaryDirectory(prefix="reddington-studio-context-") as scratch, patch.dict(os.environ):
        root = Path(scratch)
        program, weights = pinned_model(root)
        log = root / "peer.log"
        args = ["--alias", policy["model_alias"], "--no-context-shift"]
        with server(program, weights, log, args) as port, sync_playwright() as api:
            tokens = configure(root, port, policy)
            browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
            cases = []
            for width, height in ((1440, 900), (390, 844)):
                with launch(test_binary(), root / f"studio-{width}.sqlite") as base:
                    page = browser.new_page(viewport={"width": width, "height": height})
                    cases.append(exercise(page, base, tokens, width, height))
                    page.close()
            browser.close()
        requests = log.read_text().count("POST /v1/chat/completions")
        assert requests == len(cases)
    print(json.dumps({
        "computer": "linux-cpu", "build": test_binary().parent.name,
        "llama_cpp": PIN["llama_cpp"], "llama_archive_sha256": PIN["llama_archive_sha256"],
        "weights_sha256": PIN["weights_sha256"], "network_interfaces": names,
        "chat_completion_requests": requests, "browser_cases": cases,
    }, indent=2))


if __name__ == "__main__":
    main()
