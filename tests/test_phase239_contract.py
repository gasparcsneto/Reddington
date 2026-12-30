"""Guard migration compatibility and the authorization boundary for timed signals."""

from pathlib import Path
import json
import unittest

ROOT = Path(__file__).resolve().parents[1]


class WaitDeadlineContract(unittest.TestCase):
    def test_model_exposes_absolute_dates_and_bounded_signals(self):
        schema = json.loads((ROOT / "src/openapi.json").read_text())["components"]["schemas"]["Node"]
        properties = schema["properties"]
        self.assertEqual(properties["node_version"]["enum"], [1, 2, 3])
        self.assertEqual(properties["wait_until_ms"]["maximum"], 253402300799999)
        self.assertEqual(properties["wait_ms"]["maximum"], 86400000)
        self.assertEqual(properties["wait_for_signal"]["type"], "boolean")

    def test_callback_verifies_timer_mode_and_deadline_before_consumption(self):
        storage = (ROOT / "src/workflow_wait_webhook.rs").read_text()
        self.assertEqual(storage.count("t.signal=1 AND (t.wake_ms IS NULL OR t.wake_ms>"), 2)
        self.assertIn("MIN(?5, COALESCE(t.wake_ms,?5))", storage)
        deliver = storage.split("pub fn deliver_wait_webhook(", 1)[1]
        self.assertLess(deliver.index("authorize(&tx"), deliver.index("resume_wait_in_transaction(&tx"))
        self.assertLess(deliver.index("resume_wait_in_transaction(&tx"), deliver.index("state='consumed'"))
        self.assertIn("tests/studio_phase239_wait_deadlines_smoke.py --browser",
                      (ROOT / ".github/workflows/phase-0.yml").read_text())
