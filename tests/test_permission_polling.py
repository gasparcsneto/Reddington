"""Regression for the bounded permission-smoke polling helper."""
import unittest
from unittest.mock import patch

from studio_permission_api_smoke import wait_for_approval


def snapshot(state, step):
    return {"state": state, "steps": [{"node_id": "ask", "state": step}]}


class PermissionPollingTest(unittest.TestCase):
    def test_delayed_worker_gate_is_observed(self):
        waiting = snapshot("running", "waiting")
        gate = snapshot("running", "awaiting_approval")
        with patch("studio_permission_api_smoke.call", side_effect=[waiting] * 45 + [gate]) as call, \
             patch("studio_permission_api_smoke.time.monotonic", return_value=0), \
             patch("studio_permission_api_smoke.time.sleep") as sleep:
            self.assertEqual(wait_for_approval("http://unused", 1), gate)
            self.assertEqual(call.call_count, 46)
            self.assertEqual(sleep.call_count, 45)

    def test_terminal_run_does_not_pass(self):
        with patch("studio_permission_api_smoke.call", return_value=snapshot("succeeded", "succeeded")), \
             patch("studio_permission_api_smoke.time.monotonic", return_value=0), \
             patch("studio_permission_api_smoke.time.sleep") as sleep:
            with self.assertRaises(AssertionError):
                wait_for_approval("http://unused", 1)
            sleep.assert_not_called()

    def test_elapsed_deadline_is_a_failure(self):
        with patch("studio_permission_api_smoke.call", return_value=snapshot("running", "waiting")), \
             patch("studio_permission_api_smoke.time.monotonic", side_effect=[0, 0, 10]), \
             patch("studio_permission_api_smoke.time.sleep"):
            with self.assertRaises(AssertionError):
                wait_for_approval("http://unused", 1)


if __name__ == "__main__":
    unittest.main()
