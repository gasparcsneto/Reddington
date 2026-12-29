"""Phase 188: the persona a workspace's new chat threads begin with."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase188ContractTests(unittest.TestCase):
    def test_it_is_open_to_who_may_change_threads(self):
        api = read("src/studio_chat_api.rs")
        for name in ("read_default_persona", "set_default_persona"):
            start = api.index(f"async fn {name}(")
            body = api[start:api.index("\n}\n", start)]
            self.assertLess(body.index("operator(&access, &identity)?;"), body.index("db(store"))

    def test_an_older_store_gains_the_table(self):
        self.assertIn("CREATE TABLE IF NOT EXISTS chat_default_personas(", read("src/studio_chat.rs"))
        self.assertIn("crate::studio_chat::migrate_default_persona(&tx)?;", read("src/sqlite.rs"))

    def test_the_audit_log_is_not_given_the_text(self):
        chat = read("src/studio_chat.rs")
        start = chat.index("pub fn set_default_persona(")
        audit = chat[chat.index("AuditDraft {", start):chat.index("pub fn delete_chat_session(", start)]
        self.assertIn("metadata: serde_json::json!({})", audit)

    def test_it_is_written_down_and_run_in_ci(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn("python3 tests/studio_phase188_default_persona_smoke.py", steps)
        self.assertIn("python3 tests/studio_phase188_default_persona_smoke.py --browser", steps)
        self.assertIn("### A persona for new chat threads (Phase 188)", read("CHANGELOG.md"))
        self.assertIn("## Phase 188: a persona for new chat threads", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a persona for new chat threads (Phase 188)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
