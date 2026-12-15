"""Run a real GGUF model on loopback and exercise the Studio with Chromium."""

import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from urllib.request import urlopen

from playwright.sync_api import expect, sync_playwright

from effects_smoke import sink
from process_smoke import api, until_done
from server_harness import launch, test_binary


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def wait_ready(process, address):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline and process.poll() is None:
        try:
            with urlopen(f"http://127.0.0.1:{address}/health", timeout=.3) as response:
                if response.status == 200:
                    return
        except OSError:
            time.sleep(.1)
    raise TimeoutError("llama.cpp did not become ready")


def exercise(base, peer):
    api(base, "/api/workflows", {"workflow": {
        "id": "controlled", "name": "Controlled", "schema_version": 1,
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "result", "kind": "set", "fields": {"checked": True}}],
        "edges": [{"from": "start", "to": "result"}],
    }})
    run = api(base, "/api/runs", {"workflow_id": "controlled"})["run_id"]
    until_done(base, run)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path="/usr/bin/chromium", args=["--no-sandbox"])
        page = browser.new_page(viewport={"width": 390, "height": 844})
        page.goto(base)
        page.get_by_text("Local agent", exact=True).click()
        provider = page.get_by_label("Provider")
        provider.select_option("llama-local")
        prompt = page.get_by_label("Prompt", exact=True)
        send = page.get_by_role("button", name="Send turn")
        prompt.fill("In one short sentence, tell me what two plus two equals.")
        send.click()
        expect(page.locator("#status")).to_have_text("Local inference completed.", timeout=25000)
        answer = page.locator("#agent-result").inner_text()
        assert answer.strip() and "completion_tokens" in answer
        counts = json.loads(answer.rsplit("\n\n", 1)[1])
        assert counts["prompt_tokens"] > 0 and counts["completion_tokens"] > 0
        prompt.fill("Print the integers from one to five hundred, one per line, without any explanation.")
        send.click()
        cancel = page.get_by_role("button", name="Cancel prompt")
        expect(cancel).to_be_visible()
        expect(page.locator("#agent-result")).not_to_have_text("", timeout=10000)
        cancel.click()
        expect(page.locator("#status")).to_have_text("Local prompt cancelled.")
        prompt.fill("Write a sentence about rain.")
        send.click()
        expect(page.locator("#status")).to_have_text("Local inference completed.", timeout=25000)
        provider.select_option("deterministic-local")
        page.get_by_label("Profile", exact=True).fill("local")
        prompt.fill("Operator requests a controlled reservation")
        send.click()
        expect(page.locator("#status")).to_contain_text("Recorded turn")
        page.get_by_text("Tool approval", exact=True).click()
        page.get_by_label("Completed run ID").fill(str(run))
        reservation = page.get_by_label("Reservation reference")
        reservation.fill("test-denied")
        page.get_by_role("button", name="Request reservation").click()
        expect(page.locator("#effect-result")).to_contain_text('"state": "awaiting_approval"')
        assert peer.received == []
        page.get_by_role("button", name="Deny reservation").click()
        expect(page.locator("#effect-result")).to_contain_text('"state": "cancelled"')
        assert peer.received == []
        reservation.fill("test-approved")
        page.get_by_role("button", name="Request reservation").click()
        expect(page.locator("#effect-result")).to_contain_text('"reservation": "test-approved"')
        page.get_by_role("button", name="Approve reservation").click()
        for _ in range(20):
            page.get_by_role("button", name="Refresh status").click()
            if '"state": "confirmed"' in page.locator("#effect-result").inner_text():
                break
            time.sleep(.1)
        expect(page.locator("#effect-result")).to_contain_text('"state": "confirmed"')
        assert peer.active == {"test-approved"}
        assert page.evaluate("document.documentElement.scrollWidth === innerWidth")
        browser.close()
        return counts


def main():
    with tempfile.TemporaryDirectory(prefix="reddington-model-") as tmp:
        root = Path(tmp)
        address = port()
        socket_path = root / "effect.sock"
        policy = root / "policy.json"
        policy.write_text(json.dumps({"socket": str(socket_path), "replay_safe": True, "grants": [{
            "profile": "local", "workflow": "controlled", "revision": 1, "tool": "local.reservation",
            "compensate": False,
        }]}))
        program = Path(os.environ["REDDINGTON_TEST_LLAMA"]).resolve()
        weights = Path(os.environ["REDDINGTON_TEST_GGUF"]).resolve()
        with (root / "server.log").open("w") as logs:
            peer = subprocess.Popen([str(program), "--host", "127.0.0.1", "--port", str(address),
                                     "-m", str(weights), "-c", "768", "-t", "1", "-ngl", "0",
                                     "--parallel", "1"], stdout=logs, stderr=logs)
            try:
                wait_ready(peer, address)
                os.environ["REDDINGTON_LLAMA_PORT"] = str(address)
                os.environ["REDDINGTON_MODEL_BRIDGE"] = str(Path("integrations/llama_stream.py").resolve())
                os.environ["REDDINGTON_EFFECTS_POLICY"] = str(policy)
                with launch(test_binary(), root / "workflow.sqlite") as base, sink(socket_path) as effects:
                    counts = exercise(base, effects)
                    print(json.dumps({"computer": "linux-cpu", "build": test_binary().parent.name,
                                      "real_stream": True, "browser_cancel_and_new_prompt": True,
                                      "tool_approved": True, "tool_denied": True, "provider_usage": counts}))
            finally:
                peer.terminate()
                try:
                    peer.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    peer.kill()
                    peer.wait()


if __name__ == "__main__":
    main()
