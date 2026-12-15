"""Verify the semantic search UI with local Chromium and authenticated HTTP."""

import argparse
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from identity_smoke import auth_file, call, signin
from memory_semantic_api_smoke import OPTIONS, read_state, until
from server_harness import launch, test_binary
from studio_mcp_workflow_smoke import sign_in

VIEWPORTS = [(1440, 900), (390, 844)]
PARAPHRASE = "crédito para pegar o ônibus"
VALUE = "recarregar o bilhete de transporte coletivo"
LITERAL = "/api/memory-search/alpha"
SEMANTIC = "/api/memory-semantic-search/alpha"
HOLD = """
(() => {
  const fetchNow = window.fetch.bind(window);
  window.fetch = async (path, options) => {
    const response = await fetchNow(path, options);
    const delayed = window.holdMemoryMode;
    if (delayed?.path !== path) return response;
    window.holdMemoryMode = null;
    // Buffer a real response so it can arrive even after the UI aborts the old fetch.
    const buffered = new Response(await response.text(), {
      status: delayed.status ?? response.status, headers: response.headers,
    });
    await new Promise(resolve => {
      window.releaseMemoryMode = resolve;
      document.documentElement.dataset.memoryModeHeld = 'true';
    });
    return buffered;
  };
})();
"""


def mode_label(page):
    return page.get_by_role("combobox", name="Search mode", exact=True)


def submit(page, text):
    field = page.get_by_label("Search notes", exact=True)
    field.fill(text)
    field.press("Enter")


def open_memory(page):
    page.get_by_text("Local agent", exact=True).press("Enter")


def release_late_result(page):
    page.evaluate("""async () => {
      const release = window.releaseMemoryMode;
      window.releaseMemoryMode = null;
      delete document.documentElement.dataset.memoryModeHeld;
      release();
      await new Promise(resolve => setTimeout(resolve, 0));
    }""")


def verify_unavailable(page, base, tokens):
    sign_in(page, base, tokens, "operator")
    open_memory(page)
    expect(mode_label(page)).to_be_hidden()
    page.get_by_role("button", name="Sign out").press("Enter")
    expect(page.get_by_label("Access token")).to_be_visible()
    sign_in(page, base, tokens, "alpha")
    open_memory(page)
    mode = mode_label(page)
    expect(mode).to_have_value("literal")
    mode.press("End")
    expect(mode).to_have_value("semantic")
    submit(page, PARAPHRASE)
    status = page.get_by_role("status").filter(has_text="Semantic search is unavailable")
    expect(status).to_contain_text("Choose Literal text")
    expect(mode).to_have_value("semantic")
    mode.press("Home")
    submit(page, PARAPHRASE)
    expect(page.locator("#memory-search-status")).to_have_text("No matching notes.")


def verify_real(page, base, database, tokens, capture=None):
    page.add_init_script(HOLD)
    errors, posts, reads = [], [], []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def trace(request):
        path = request.url.removeprefix(base)
        if request.method == "POST" and path in (LITERAL, SEMANTIC):
            posts.append((path, request.post_data_json))
        if request.method == "GET" and path.startswith("/api/memory/"):
            reads.append(path)

    page.on("request", trace)
    token = sign_in(page, base, tokens, "alpha")
    open_memory(page)
    mode = mode_label(page)
    results = page.get_by_role("list", name="Matching notes")
    status = page.locator("#memory-search-status")
    profile = page.get_by_label("Profile", exact=True)
    value = page.get_by_label("Memory value")
    more = page.get_by_role("button", name="More results")
    transit = results.get_by_role("button", name="transit", exact=True)
    expect(profile).to_have_value("alpha")
    expect(profile).to_be_disabled()
    expect(mode).to_have_value("literal")

    submit(page, PARAPHRASE)
    expect(status).to_have_text("No matching notes.")
    assert posts[-1] == (LITERAL, {"query": PARAPHRASE})

    mode.press("End")
    expect(mode).to_have_value("semantic")
    submit(page, PARAPHRASE)
    expect(status).to_have_text("Showing 1 note ranked by similarity.")
    expect(transit).to_be_focused()
    expect(more).to_be_hidden()
    expect(results).not_to_contain_text(VALUE)
    expect(results).not_to_contain_text("foreign")
    expect(value).to_have_value("")
    assert posts[-1] == (SEMANTIC, {"query": PARAPHRASE})
    assert reads == []
    if capture is not None:
        page.locator("#agent-memory-editor").screenshot(path=capture)
    assert page.evaluate("document.documentElement.scrollWidth === innerWidth")

    transit.press("Enter")
    expect(value).to_have_value(VALUE)
    assert reads == ["/api/memory/alpha/transit"]

    call(base, "/api/memory/alpha/dense", token=token, method="PUT", payload={"value": " a" * 2048})
    until(lambda: read_state(database, "SELECT 1 FROM memory_embedding_jobs WHERE key='dense' AND terminal=1"))
    submit(page, PARAPHRASE)
    expect(status).to_have_text("Showing 1 note ranked by similarity. The semantic index is incomplete. Some notes may be missing.")

    page.evaluate("(path) => { window.holdMemoryMode = {path} }", SEMANTIC)
    submit(page, PARAPHRASE)
    expect(page.locator("html")).to_have_attribute("data-memory-mode-held", "true")
    mode.press("Home")
    expect(mode).to_have_value("literal")
    expect(results).to_be_hidden()
    submit(page, PARAPHRASE)
    expect(status).to_have_text("No matching notes.")
    release_late_result(page)
    expect(results).to_be_hidden()
    expect(status).to_have_text("No matching notes.")

    page.evaluate("(path) => { window.holdMemoryMode = {path, status: 401} }", LITERAL)
    submit(page, "recarregar")
    expect(page.locator("html")).to_have_attribute("data-memory-mode-held", "true")
    mode.press("End")
    submit(page, PARAPHRASE)
    expect(transit).to_be_focused()
    release_late_result(page)
    expect(mode).to_have_value("semantic")
    expect(transit).to_be_focused()
    assert posts[-1] == (SEMANTIC, {"query": PARAPHRASE})
    assert not errors, errors
    call(base, "/api/memory/alpha/dense", token=token, method="DELETE", status=204)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--real", action="store_true", help="use the pinned local model")
    parser.add_argument("--screenshots", type=Path, help="save the memory panel for visual inspection")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="reddington-studio-semantic-") as directory, patch.dict(os.environ), sync_playwright() as api:
        root = Path(directory)
        authority = root / "authority.json"
        database = root / "ledger.sqlite"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        for name in OPTIONS:
            os.environ.pop(name, None)
        if args.real:
            os.environ.update(zip(OPTIONS, (os.environ["REDDINGTON_TEST_LLAMA_ARCHIVE"],
                                            os.environ["REDDINGTON_TEST_EMBEDDING_GGUF"], "alpha")))
        browser = api.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
            args=["--no-sandbox"],
        )
        with launch(test_binary(), database, worker_mode="external") as base:
            if args.real:
                operator = signin(base, "operator", tokens["operator"])
                call(base, "/api/memory/alpha/transit", token=operator, method="PUT", payload={"value": VALUE})
                call(base, "/api/memory/beta/foreign", token=operator, method="PUT", payload={"value": PARAPHRASE})
                until(lambda: read_state(database, "SELECT 1 FROM memory_embedding_jobs WHERE embedding IS NOT NULL"))
            for width, height in VIEWPORTS:
                page = browser.new_page(viewport={"width": width, "height": height})
                if args.real:
                    capture = None
                    if args.screenshots:
                        args.screenshots.mkdir(parents=True, exist_ok=True)
                        capture = args.screenshots / f"studio-semantic-{width}.png"
                    verify_real(page, base, database, tokens, capture)
                else:
                    verify_unavailable(page, base, tokens)
                page.context.close()
        browser.close()
    real = ["literal_default", "metadata_only", "explicit_note_open", "partial_index",
            "stale_semantic_success", "stale_literal_401", "no_horizontal_overflow"]
    default = ["operator_literal_only", "semantic_unavailable", "explicit_literal_recovery"]
    print(json.dumps({"viewports": VIEWPORTS, "real_local_model": args.real, "checks": real if args.real else default}))


if __name__ == "__main__":
    main()
