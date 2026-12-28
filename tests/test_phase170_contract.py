"""Phase 170: the OpenAI-shaped endpoints read the caller's `Idempotency-Key`.

The running check is `studio_phase170_openai_idempotency_smoke.py`; this one needs no server.
"""
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


class Phase170Contract(unittest.TestCase):
    def test_both_handlers_admit_under_the_key_after_the_sign_in(self):
        api = read("src/published_apps_api.rs")
        chat = api[api.index("async fn chat_completions("):api.index("async fn create_response(")]
        response = api[api.index("async fn create_response("):api.index("async fn list_models(")]
        for handler in (chat, response):
            # No run is named for a caller the publication does not let in.
            self.assertLess(handler.index("authorize_published_app(&app, authorization_header(&headers)).is_err()"),
                            handler.index("admit_openai(store.clone(), &app, payload, &headers)"))
            # Every answer of the handler, a stream or not, a completion or none, says when it is a repeat.
            self.assertEqual(handler.count("mark_replayed(response, replayed)"), 2)
            self.assertNotIn("return Json(", handler)
            self.assertNotIn("submit_app(", handler)
        # Nothing admits a published run without reading the header any more.
        self.assertNotIn("async fn submit_app(", api)
        self.assertEqual(api.count("submit_keyed(store.clone(), "), 3)

    def test_a_repeat_is_answered_with_the_time_of_the_first(self):
        api = read("src/published_apps_api.rs")
        admit = api[api.index("async fn admit_openai("):api.index("fn mark_replayed(")]
        self.assertIn("let key = idempotency_header(headers)?;", admit)
        self.assertIn('submit_keyed(store.clone(), app, payload, "api", key).await?;', admit)
        self.assertIn("if !replayed {\n        return Ok((run_id, started, false));", admit)
        self.assertIn("Ok((run_id, first.created_ms, true))", admit)
        # The run's own start is the time the first request carried.
        self.assertIn("self.submit(request, now)?", read("src/published_apps.rs"))

    def test_the_header_is_set_in_one_place(self):
        api = read("src/published_apps_api.rs")
        self.assertEqual(api.count("reddington::published_apps::REPLAYED_HEADER"), 1)
        mark = api[api.index("fn mark_replayed("):api.index("/// What the run's model calls came to.")]
        self.assertIn("if replayed {", mark)
        self.assertIn('HeaderValue::from_static("true")', mark)
        self.assertEqual(api.count("mark_replayed("), 7)

    def test_the_document_names_the_header_on_both_operations(self):
        document = json.loads(read("src/openapi.json"))
        run = document["paths"]["/api/run/{slug}"]["post"]
        for path in ("/v1/chat/completions", "/v1/responses"):
            operation = document["paths"][path]["post"]
            named = [item for item in operation["parameters"] if item.get("name") == "Idempotency-Key"]
            self.assertEqual(len(named), 1, path)
            self.assertEqual(named[0]["in"], "header")
            self.assertFalse(named[0]["required"])
            self.assertEqual(named[0]["schema"], {"type": "string", "minLength": 1, "maxLength": 255, "pattern": "^[!-~]+$"})
            self.assertEqual(operation["responses"]["200"]["headers"], run["responses"]["200"]["headers"])
            self.assertIn("`Idempotency-Key` was used before with another input", operation["responses"]["409"]["description"])
            self.assertIn("Idempotent-Replayed: true", operation["description"])

    def test_the_smoke_runs_in_ci_and_the_documents_say_what_changed(self):
        self.assertIn("python3 tests/studio_phase170_openai_idempotency_smoke.py\n", read(".github/workflows/phase-0.yml"))
        self.assertIn("### An OpenAI-shaped request that is safe to send again (Phase 170)", read("CHANGELOG.md"))
        self.assertIn("## Phase 170: an OpenAI-shaped request that is safe to send again", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        readiness = read("docs/RELEASE_READINESS.md")
        self.assertIn("### Limits of an OpenAI-shaped request sent again (Phase 170)", readiness)
        self.assertNotIn("`/v1/responses`, the MCP endpoints, chat and every other write ignore", readiness)
        matrix = read("docs/PARITY_MATRIX.md")
        rows = [line for line in matrix.splitlines() if "Phase 170:" in line or "(Phase 170)" in line]
        self.assertEqual(len(rows), 2)
        # Neither row is complete: other writes still act again.
        for row in rows:
            self.assertIn("| Partial |", row)
        self.assertNotIn("the OpenAI-compatible endpoints or any other write", matrix)


if __name__ == "__main__":
    unittest.main()
