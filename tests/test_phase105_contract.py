"""Contract checks: the keep count of run data."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]")] if "#[cfg(test)]" in text else text


class Phase105ContractTests(unittest.TestCase):
    def test_the_count_is_a_setting_that_is_off_unless_set(self):
        guard = code("src/ops_guard.rs")
        self.assertIn('("REDDINGTON_RETAIN_RUN_COUNT", 1, 10_000_000),', guard)
        self.assertIn('"REDDINGTON_RETAIN_RUN_COUNT" => limits.retain_run_count = Some(value),', guard)
        self.assertIn("retain_run_count: None,", guard)
        self.assertIn(".with_run_count(self.retain_run_count)", guard)
        retention = code("src/history_retention.rs")
        self.assertIn("pub run_count: Option<u64>,", retention)
        self.assertIn("&& self.run_count.is_none()", retention)
        self.assertIn('"run_count": self.run_count,', retention)

    def test_a_run_over_the_count_goes_the_way_a_run_past_its_days_does(self):
        retention = code("src/history_retention.rs")
        purge = retention[retention.index("fn purge_history_in_transaction("):]
        # One removal for both bounds: whichever cutoff is later.
        self.assertIn("crate::run_expiry::count_cutoff(&self.connection, runs)?", purge)
        self.assertIn("let cutoff = by_age.max(by_count).unwrap_or(i64::MIN);", purge)
        self.assertEqual(purge.count("crate::run_expiry::expire("), 1)
        expiry = code("src/run_expiry.rs")
        # Ended runs only, the newest first; ties stay with the oldest kept run.
        self.assertIn("SELECT finished_ms FROM runs WHERE finished_ms IS NOT NULL\n"
                      "     ORDER BY finished_ms DESC, id DESC LIMIT 1 OFFSET ?1", expiry)
        self.assertIn("keep.checked_sub(1)", expiry)
        self.assertIn("r.finished_ms < ?1", expiry)
        # The count adds no table and no statement that removes.
        self.assertEqual(expiry.count('"DELETE FROM '), 3)

    def test_health_ci_docs_and_no_migration(self):
        self.assertIn("Number.isInteger(retention.run_count) ? `newest ${retention.run_count}`", read("web/system-health.js"))
        self.assertIn("python3 tests/studio_phase105_run_keep_count_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("# REDDINGTON_RETAIN_RUN_COUNT=10000", read(".env.example"))
        self.assertIn("(Phase 105)", read("CHANGELOG.md"))
        self.assertIn("## Phase 105: a keep count for run data", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the run keep count (Phase 105)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("`REDDINGTON_RETAIN_RUN_COUNT`", read("docs/OPERATIONAL_PROTECTION.md"))
        self.assertIn("== 68", read("tests/studio_phase105_run_keep_count_smoke.py"))


if __name__ == "__main__":
    unittest.main()
