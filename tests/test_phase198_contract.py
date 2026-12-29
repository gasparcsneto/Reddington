"""Keep both Studio surfaces, smoke modes, and parity evidence connected."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class AgentToolPresetsContract(unittest.TestCase):
    def test_studio_bindings(self):
        html = (ROOT / "web/index.html").read_text()
        for element_id in ("agent-node-tool-preset", "agent-create-tool-preset"):
            self.assertIn(f'<select id="{element_id}">', html)
        for file in ("editor.js", "visual-explorer.js"):
            self.assertIn("agentToolSelection(", (ROOT / "web" / file).read_text())

    def test_smokes_and_parity(self):
        smoke = "python3 tests/studio_phase198_agent_tool_presets_smoke.py"
        steps = [line.strip() for line in (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()]
        self.assertIn(smoke, steps)
        self.assertIn(smoke + " --browser", steps)
        self.assertIn("| Toolsets and presets | Partial |", (ROOT / "docs/PARITY_MATRIX.md").read_text())
