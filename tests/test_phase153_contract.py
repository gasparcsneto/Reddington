"""Phase 153: the test URL of a webhook trigger, what it may do and where it is wired.

The running check is `studio_phase153_webhook_test_call_smoke.py`; this one needs no server.
"""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase153ContractTests(unittest.TestCase):
    def test_the_listening_is_bounded_and_in_memory(self):
        source = read("src/webhook_listen.rs")
        for line in ('pub const TEST_PREFIX: &str = "/api/webhook-tests/";', "pub const LISTEN_MS: i64 = 120_000;",
                     "pub const KEEP_MS: i64 = 600_000;", "pub const MAX_LISTENING: usize = 32;",
                     "pub const MAX_KEPT: usize = 64;"):
            self.assertIn(line, source)
        # Nothing of it is written anywhere: no store, no file, no log line.
        for word in ("rusqlite", "Connection", "std::fs", "println!", "eprintln!", "tracing"):
            self.assertNotIn(word, source)
        self.assertIn("pub mod webhook_listen;", read("src/lib.rs"))

    def test_the_test_url_passes_the_checks_of_the_live_url(self):
        api = read("src/studio_triggers_api.rs")
        self.assertIn('"/api/webhook-tests/{*webhook_path}"', api)
        self.assertIn('"/api/triggers/{id}/listen"', api)
        admitted = api[api.index("async fn deliver_admitted"):]
        admitted = admitted[:admitted.index("\nasync fn ", 10)]
        # Only the paused refusal is skipped for a test call.
        self.assertEqual(re.findall(r"&& !test\b", admitted), ["&& !test"])
        self.assertIn("if !registration.enabled && !test {", admitted)
        # The call is taken after the address, the sign-in and the preparing of the run.
        order = [admitted.index(mark) for mark in ("allowed_ips", "authorize_webhook(", "prepare_webhook_test_call(",
                                                   "listeners().take(")]
        self.assertEqual(order, sorted(order))
        self.assertIn('"not_listening"', admitted)
        # What is shown is what the workflow is handed.
        self.assertIn("let sanitized = sanitize_headers(&header_pairs);", admitted)
        # (Since Phase 156 the body is known only once the files of the call are stored.)
        self.assertIn("let shown = test.then(|| (sanitized.clone(), query_map.clone()));", admitted)
        self.assertIn("let shown = shown.zip(prepared.as_ref().ok().map(|(_, body, _)| body.clone()));", admitted)
        # The three routes of the editor's side ask for an operator, like the other trigger routes.
        for handler in ("async fn listen(", "async fn listening(", "async fn stop_listening("):
            body = api[api.index(handler):]
            self.assertIn("operator(&access, &identity)?;", body[:body.index("\n}\n")], handler)

    def test_the_store_starts_a_paused_trigger_for_a_test_call_only(self):
        store = read("src/studio_triggers.rs")
        self.assertIn("pub fn prepare_webhook_test_call(", store)
        live = store[store.index("pub fn prepare_webhook_fire("):]
        live = live[:live.index("\n    }\n")]
        # The live call never starts a paused trigger; only the test call asks for that.
        self.assertIn("self.prepare_webhook_call(path, method, headers, query, body, false)", live)
        test = store[store.index("pub fn prepare_webhook_test_call("):]
        test = test[:test.index("\n    }\n")]
        self.assertIn("self.prepare_webhook_call(path, method, headers, query, body, true)", test)
        self.assertEqual(store.count("self.prepare_webhook_call("), 2)

    def test_outside_callers_reach_it_as_they_reach_the_live_url(self):
        main = read("src/main.rs")
        self.assertGreaterEqual(main.count("webhook_listen::TEST_PREFIX"), 3)
        # The editor's side stays with the Studio: it is under /api/triggers.
        self.assertIn('("/api/triggers", Viewer, Editor)', read("src/access_roles.rs"))

    def test_the_editor_has_the_button_where_the_webhook_is(self):
        page = read("web/index.html")
        block = page[page.index('id="trigger-webhook-runtime"'):]
        block = block[:block.index('id="trigger-test-fire"')]
        for mark in ('id="trigger-listen"', 'id="trigger-listen-fields" hidden', 'id="trigger-test-url" readonly',
                     'id="trigger-listen-status"', 'id="trigger-listen-result"'):
            self.assertIn(mark, block)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("trigger-listen", header)
        script = read("web/trigger-runtime.js")
        self.assertIn("export function listenLine(", script)
        self.assertIn("/listen`", script)
        # What arrived is written as text, never as markup.
        self.assertNotIn("innerHTML = JSON", script)
        self.assertIn("result.textContent = JSON.stringify(", script)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase153_webhook_test_call_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Listening for a test call on a webhook (Phase 153)", read("CHANGELOG.md"))
        self.assertIn("## Phase 153: listening for a test call on a webhook", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the webhook test call (Phase 153)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 153 (`src/webhook_listen.rs`)", read("docs/PARITY_MATRIX.md"))
        self.assertIn("/api/webhook-tests/{path}", read("README.md"))
        # The OpenAPI document does not list trigger routes; it says nothing of these either.
        self.assertNotIn("webhook-tests", read("src/openapi.json"))


if __name__ == "__main__":
    unittest.main()
