"""Waiting prompts retain the provider snapshot instead of silently changing it."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase123Contract(unittest.TestCase):
    def test_queue_fences_provider_before_admission(self):
        queue = (ROOT / "src/harness_queue.rs").read_text()
        self.assertIn("provider: ModelProvider", queue)
        self.assertIn("provider == &self.provider", queue)
        self.assertIn("claim.matches_configuration(provider, permission_mode)", queue)
        self.assertIn("CONFIG_CHANGED", queue)
        self.assertIn("studio_phase123_queue_provider_fence_smoke.py",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
