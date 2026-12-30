"""Version pins are part of the node document and qualified through Chromium."""
from pathlib import Path
import json
import unittest

ROOT = Path(__file__).resolve().parents[1]


class NodeVersionContract(unittest.TestCase):
    def test_node_pin_is_optional_and_reported_in_openapi(self):
        api = json.loads((ROOT / "src/openapi.json").read_text())
        schema = api["components"]["schemas"]["Node"]
        self.assertEqual(schema["properties"]["node_version"]["enum"], [1, 2, 3])
        self.assertNotIn("node_version", schema["required"])

    def test_gate_runs_browser_smoke_after_install(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        script = "python3 tests/studio_phase229_node_versions_smoke.py --browser"
        self.assertEqual(ci.count(script), 1)
        self.assertLess(ci.index("npx playwright install --with-deps chromium"), ci.index(script))
