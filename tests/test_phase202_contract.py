"""Published attachment admission is scoped to the invocation, not a public vault upload."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class PublishedAttachmentContract(unittest.TestCase):
    def test_admission_before_read_and_recheck_before_writes(self):
        api = (ROOT / "src/published_apps_api.rs").read_text()
        handler = api[api.index("async fn run_with_files("):api.index("async fn chat_completions(")]
        self.assertLess(handler.index("authorize_published_app(&app"), handler.index("Room::take"))
        self.assertLess(handler.index("Room::take"), handler.index("axum::body::to_bytes"))
        self.assertLess(handler.index("authorize_published_app(&current"), handler.index("store.keep_webhook_files"))
        self.assertIn("current.workspace_id != app.workspace_id", handler)
        self.assertIn("current.auth_env_var != app.auth_env_var", handler)
        self.assertIn("let _room = room;", handler)
        self.assertLess(handler.index("store.keep_webhook_files"), handler.index("store.submit_published_request"))
        self.assertLess(handler.index("store.submit_published_request"), handler.index("store.release_file_receipts"))
        self.assertNotIn("discard_webhook_files", handler)
        self.assertIn("IDEMPOTENCY_HEADER", handler)
        self.assertIn("Form::Run", handler)
        self.assertIn("APP_FILE_BODY_BYTES", handler)

    def test_runner_has_no_vault_upload_and_ci_covers_the_route(self):
        runner = (ROOT / "web/app-runner.js").read_text()
        self.assertNotIn("/api/files/upload", runner)
        self.assertIn("new FormData()", runner)
        self.assertIn("requestBody.append('files', file)", runner)
        self.assertIn("attach.disabled = !authRequired", runner)
        self.assertIn("studio_phase202_published_attachments_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
        self.assertIn("Phase 202-R", (ROOT / "docs/PARITY_MATRIX.md").read_text())


if __name__ == "__main__":
    unittest.main()
