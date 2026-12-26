"""Contract checks for release readiness: the browser audit, changelog and readiness notes."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase43ContractTests(unittest.TestCase):
    def test_the_browser_audit_runs_in_ci_with_a_pinned_driver(self):
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_release_e2e.py", workflow)
        self.assertRegex(workflow, r"npm install [^\n]*playwright@\d+\.\d+\.\d+")
        self.assertLess(workflow.index("cargo build --locked"), workflow.index("tests/studio_release_e2e.py"))
        audit = (ROOT / "tests" / "e2e" / "release_audit.cjs").read_text()
        # Every step is recorded, and page errors or unexpected HTTP errors fail the audit.
        self.assertGreaterEqual(len(re.findall(r"await step\(", audit)), 9)
        self.assertIn("page.on('pageerror'", audit)
        self.assertIn("response.status() >= 400", audit)
        self.assertIn("failed.length || problems.length ? 1 : 0", audit)

    def test_changelog_and_readiness_match_the_code(self):
        # The last migration in the chain sets the version the changelog must name.
        version = re.search(r"SCHEMA_VERSION: i64 = (\d+)", (ROOT / "src" / "run_token_relay.rs").read_text()).group(1)
        changelog = (ROOT / "CHANGELOG.md").read_text()
        self.assertIn(f"`user_version` is {version}", changelog)
        self.assertIn("## Unreleased", changelog)
        # Nothing is presented as released before the owner approves it.
        self.assertNotRegex(changelog, r"##\s*\[?v?1\.0\.0")
        self.assertIn('version = "0.1.0"', (ROOT / "Cargo.toml").read_text())
        kinds = (ROOT / "src" / "studio_system.rs").read_text()
        kinds = kinds[kinds.index("STUDIO_NODE_KINDS"):kinds.index("];", kinds.index("STUDIO_NODE_KINDS"))]
        for kind in re.findall(r'"([a-z_]+)"', kinds):
            self.assertIn(f"`{kind}`", changelog, f"{kind} missing from the changelog")
        readiness = (ROOT / "docs" / "RELEASE_READINESS.md").read_text()
        self.assertIn(f"to {version}", readiness)
        self.assertIn("Needs the owner", readiness)
        self.assertIn("docs/RELEASE_READINESS.md", (ROOT / "README.md").read_text())


if __name__ == "__main__":
    unittest.main()
