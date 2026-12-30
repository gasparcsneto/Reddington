import json
from pathlib import Path
import unittest

from rades.ledger import validate_plan

ROOT = Path(__file__).resolve().parents[1]


class ParityClosureContract(unittest.TestCase):
    def test_catalog_and_dependency_graph_cover_every_partial(self):
        plan = json.loads((ROOT / "docs/rades/studio-parity-closure-plan.json").read_text())
        self.assertEqual(len(plan["audit"]), 137)
        self.assertEqual(len(plan["preserved_chain"]), 55)
        self.assertEqual({row["id"] for row in plan["audit"]},
                         {task["id"] for task in plan["tasks"]} | set(plan["deferred"]))
        self.assertEqual(plan["tasks"][0]["id"], "PARITY-H13")
        self.assertEqual(plan["status"]["total"]["percent_complete"], 18.67)
        validate_plan(plan)

    def test_toolset_smokes_run_in_ci(self):
        commands = {line.strip() for line in (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()}
        self.assertIn("python3 tests/studio_phase204_named_agent_toolsets_smoke.py", commands)
        self.assertIn("python3 tests/studio_phase204_named_agent_toolsets_smoke.py --browser", commands)
