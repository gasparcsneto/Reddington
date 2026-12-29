"""Keep the installation capacity check on the shared report and its smokes in CI."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class DatabaseCapacityContract(unittest.TestCase):
    def test_doctor_and_http_share_the_installation_check(self):
        self.assertIn("database_capacity(store),", read("src/studio_system.rs"))
        self.assertIn("self_check(&mut store)", read("src/studio_doctor.rs"))
        self.assertIn("db(store, reddington::studio_system::self_check)", read("src/studio_system_api.rs"))

    def test_ci_checks_real_server_and_browser(self):
        script = "python3 tests/studio_phase194_database_capacity_smoke.py"
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn(script, steps)
        self.assertIn(script + " --browser", steps)

    def test_diagnostic_is_partial_parity(self):
        matrix = read("docs/PARITY_MATRIX.md")
        self.assertIn("| Command Guard and disk safety | Partial |", matrix)
        self.assertIn("### SQLite filesystem capacity (Phase 194)", read("CHANGELOG.md"))
        self.assertIn("## Phase 194: check SQLite filesystem capacity", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the SQLite filesystem capacity check (Phase 194)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
