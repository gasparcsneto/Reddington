"""Static contract for the operator-seeded Git project path."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase113Contract(unittest.TestCase):
    def test_operator_seed_only_and_no_supervisor_git_on_resume(self):
        git = read("src/harness_git.rs")
        api = read("src/harness_api.rs")
        harness = read("src/harness.rs")
        self.assertIn("pub repository: Option<harness_git::Seed>", harness)
        self.assertIn("#[serde(deny_unknown_fields)]", git)
        self.assertIn("sandbox::command_line(session, &script", git)
        self.assertIn('.env("GIT_ALLOW_PROTOCOL", "file")', git)
        self.assertIn("trusted_bundle(source)?", git)
        self.assertIn("return Ok(Some(harness_git::check_ready(sandboxed)?));", api)
        self.assertNotIn("Command::new", api)
        self.assertNotIn("seed.bundle", api)

    def test_sandbox_owns_preparation_and_removal_invalidates_resume(self):
        git = read("src/harness_git.rs")
        sqlite = read("src/sqlite.rs")
        sandbox = read("src/sandbox.rs")
        self.assertIn("REFERENCES agent_sandboxes(session_key) ON DELETE CASCADE", git)
        self.assertIn("crate::harness_git::migrate(&tx)?", sqlite)
        self.assertIn("crate::harness_git::SCHEMA_VERSION", sqlite)
        self.assertIn("UPDATE chat_harness_sessions SET acp_session_id=NULL", sandbox)
        self.assertIn("sqlite::", git)
        self.assertIn("SQLite \x60user_version\x60 is 67.", read("CHANGELOG.md"))

    def test_root_smoke_docker_and_evidence(self):
        self.assertIn("python3 tests/studio_phase113_git_threads_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("tzdata git", read("Dockerfile"))
        self.assertIn("Phase 113", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("Git branch and worktree per session; setup and teardown scripts | Partial", read("docs/PARITY_MATRIX.md"))
        self.assertIn("Harness · Git", read("web/cloudroom-chat.js"))


if __name__ == "__main__":
    unittest.main()
