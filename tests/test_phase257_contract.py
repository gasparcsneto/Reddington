"""Contract for the process dashboard and diagnostics attachment."""
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase257ContractTests(unittest.TestCase):
    def test_release_contract_covers_download_without_extensible_fields(self):
        spec = json.loads((ROOT / "src/openapi.json").read_text())
        operation = spec["paths"]["/api/system/diagnostics"]["get"]
        self.assertIn("403", operation["responses"])
        headers = operation["responses"]["200"]["headers"]
        self.assertEqual(headers["Cache-Control"]["schema"]["const"], "no-store")
        report = spec["components"]["schemas"]["SystemDiagnostics"]
        self.assertIs(report["additionalProperties"], False)
        self.assertIs(report["properties"]["database"]["additionalProperties"], False)
        self.assertIs(report["properties"]["queue"]["additionalProperties"], False)

    def test_parity_uses_runtime_and_browser_evidence(self):
        matrix = (ROOT / "docs/PARITY_MATRIX.md").read_text()
        self.assertIn("| Dashboard and diagnostics | Has |", matrix)
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase257_process_diagnostics_smoke.py", ci)
        self.assertIn("studio_phase194_database_capacity_smoke.py --browser", ci)
