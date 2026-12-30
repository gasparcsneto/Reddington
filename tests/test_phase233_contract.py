"""The SQL Merge acceptance smoke runs against the server and Chromium."""

from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class SqlMergeContract(unittest.TestCase):
    def test_ci_runs_the_browser_acceptance(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase233_sql_merge_smoke.py --browser"
        self.assertEqual(workflow.count(smoke), 1)
        self.assertLess(workflow.index("npx playwright install --with-deps chromium"), workflow.index(smoke))
