"""Exercise a pinned local GGUF through the authenticated Studio in Chromium."""

import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tarfile
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call
from local_model_smoke import port, wait_ready
from profile_inference_smoke import BRIDGE, observed
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

ROOT = Path(__file__).resolve().parents[1]
PIN = json.loads((ROOT / "docs/phase-1/evidence/continuity-006-offline.json").read_text())
ROUTE = "/api/agents/alpha/session-1/model-turns"


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def choose_profile_model(page):
    page.get_by_text("Local agent", exact=True).press("Enter")
    provider = page.get_by_role("combobox", name="Provider")
    expect(provider.locator('option[value="llama-local"]')).to_have_count(1)
    provider.press("End")
    expect(provider).to_have_value("llama-local")
    expect(page.get_by_label("Profile", exact=True)).to_have_value("alpha")
    expect(page.get_by_label("Profile", exact=True)).to_be_disabled()
    expect(page.get_by_label("Session", exact=True)).to_be_enabled()
    expect(page.get_by_label("Memory key")).to_be_disabled()
    expect(page.get_by_label("Pure tool")).to_be_disabled()
    expect(page.locator("#agent-skill-panel")).to_be_hidden()


def completed_turn(page, base, token, text):
    page.get_by_label("Prompt", exact=True).fill(text)
    page.get_by_role("button", name="Send turn").press("Enter")
    expect(page.locator("#status")).to_have_text("Local inference completed.", timeout=25000)
    expect(page.locator("#agent-model-turn-state")).to_contain_text("Saved")
    key = page.get_by_label("Turn request key").input_value()
    recorded = call(base, f"{ROUTE}/{key}", token=token)
    assert recorded["state"] == "succeeded" and recorded["result"]["text"].strip()
    usage = recorded["result"]["usage"]
    assert usage["prompt_tokens"] > 0 and usage["completion_tokens"] > 0
    expect(page.get_by_label("Agent result")).to_contain_text(recorded["result"]["text"].strip())
    expect(page.get_by_label("Agent result")).to_contain_text("completion_tokens")
    return key, recorded


def exercise(page, base, tokens, width, height):
    failures, prompts = [], []
    page.on("pageerror", lambda error: failures.append(str(error)))

    def trace(request):
        if request.method == "POST" and request.url.endswith("/model-turns"):
            prompts.append(request.post_data_json)

    page.on("request", trace)
    token = sign_in(page, base, tokens, "alpha")
    choose_profile_model(page)
    first_key, first = completed_turn(page, base, token, "Give one short sentence about rain.")
    assert prompts[0] == {"request_key": first_key, "input": "Give one short sentence about rain."}
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    prompt = page.get_by_label("Prompt", exact=True)
    prompt.fill("Print the integers from one to five hundred, one per line, without explanation.")
    page.get_by_role("button", name="Send turn").press("Enter")
    cancel = page.get_by_role("button", name="Cancel prompt")
    expect(cancel).to_be_focused()
    result = page.get_by_label("Agent result")
    expect(result).not_to_have_text("", timeout=10000)
    cancel_key = page.get_by_label("Turn request key").input_value()
    page.keyboard.press("Enter")
    expect(page.locator("#status")).to_have_text("Local prompt cancelled.")
    expect(result).to_be_empty()
    cancelled = observed(base, token, cancel_key, "cancelled", route=ROUTE)
    assert cancelled["result"] is None
    page.get_by_role("button", name="Check turn").press("Enter")
    expect(page.locator("#agent-model-turn-state")).to_contain_text("Cancelled")
    completed_turn(page, base, token, "Give one short sentence about sunlight.")

    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_role("button", name="Sign in", exact=True)).to_be_visible()
    replacement = sign_in(page, base, tokens, "alpha")
    assert replacement != token
    choose_profile_model(page)
    page.get_by_label("Turn request key").fill(first_key)
    page.get_by_role("button", name="Check turn").press("Enter")
    expect(page.locator("#agent-model-turn-state")).to_have_text(f"Turn #{first['id']} · Saved")
    expect(page.get_by_label("Agent result")).to_contain_text(first["result"]["text"].strip())
    assert len(prompts) == 3

    beta = sign_in(page, base, tokens, "beta")
    page.get_by_text("Local agent", exact=True).press("Enter")
    expect(page.locator("#agent-model option")).to_have_count(1)
    expect(page.locator("#agent-model")).to_have_value("deterministic-local")
    expect(page.locator("#agent-model-receipt")).to_be_hidden()
    call(base, f"{ROUTE}/{first_key}", token=beta, status=403)
    assert not failures
    return {
        "viewport": [width, height],
        "streamed_text_before_cancel": True,
        "post_cancel_success": True,
        "confirmed_result_after_new_login": True,
        "other_profile_denied": True,
        "provider_usage": first["result"]["usage"],
    }


def main():
    archive = Path(os.environ["REDDINGTON_TEST_LLAMA_ARCHIVE"]).resolve()
    weights = Path(os.environ["REDDINGTON_TEST_GGUF"]).resolve()
    archive_sha = sha256(archive)
    weights_sha = sha256(weights)
    assert archive_sha == PIN["llama_archive_sha256"] and weights_sha == PIN["weights_sha256"]
    with TemporaryDirectory(prefix="reddington-profile-studio-") as tmp, patch.dict(os.environ):
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        with tarfile.open(archive, "r:gz") as bundle:
            bundle.extractall(root, filter="data")
        program = root / "llama-b7966/llama-server"
        address = port()
        with (root / "server.log").open("w") as logs, subprocess.Popen(
            [str(program), "--host", "127.0.0.1", "--port", str(address), "-m", str(weights),
             "-c", "768", "-t", "1", "-ngl", "0", "--parallel", "1"],
            stdout=logs, stderr=logs,
        ) as peer:
            try:
                wait_ready(peer, address)
                os.environ.update(REDDINGTON_AUTH_FILE=str(auth),
                                  REDDINGTON_LLAMA_PORT=str(address),
                                  REDDINGTON_MODEL_BRIDGE=str(BRIDGE),
                                  REDDINGTON_MODEL_CONFIG_ID="smollm2-q4-k-m",
                                  REDDINGTON_MODEL_PROFILES="alpha")
                with launch(test_binary(), root / "profile.sqlite") as base, sync_playwright() as api:
                    browser = api.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
                    results = []
                    for width, height in ((1440, 900), (390, 844)):
                        page = browser.new_page(viewport={"width": width, "height": height})
                        results.append(exercise(page, base, tokens, width, height))
                        page.close()
                    browser.close()
            finally:
                peer.terminate()
                try:
                    peer.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    peer.kill()
                    peer.wait()
    print(json.dumps({
        "computer": "linux-cpu", "build": test_binary().parent.name, "llama_cpp": PIN["llama_cpp"],
        "llama_archive_sha256": archive_sha, "weights": PIN["weights"],
        "weights_sha256": weights_sha, "weights_revision": PIN["weights_revision"],
        "context_tokens": 768, "model_threads": 1, "browser_cases": results,
        "network_interfaces": [name for _, name in socket.if_nameindex()],
    }, indent=2))


if __name__ == "__main__":
    main()
