"""Keep form expiry and callback acknowledgement on the existing admission paths."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(name):
    return (ROOT / name).read_text()


class FormDeadlineContract(unittest.TestCase):
    def test_grant_creation_samples_an_authorized_clock_after_the_write_lock(self):
        store = (ROOT / "src/workflow_wait_webhook.rs").read_text()
        grant = store.split("pub fn grant_wait_webhook(", 1)[1].split("pub fn revoke_wait_webhook(", 1)[0]
        self.assertLess(grant.index("let tx = self.write()?;"), grant.index("let now = clock()?;"))
        self.assertLess(grant.index("let now = clock()?;"), grant.index("INSERT OR IGNORE"))

    def test_expiry_uses_the_waiting_step_and_cannot_auto_approve(self):
        source = read("src/workflow_human_input.rs")
        self.assertIn("s.state='waiting_human'", source)
        self.assertIn("t.require_decision=0", source)
        self.assertIn("step.human_timed_out", source)
        self.assertIn("now >= deadline", source)
        self.assertIn("crate::workflow_human_input::expire_due(&tx, now)?;", read("src/sqlite.rs"))

    def test_callback_ack_and_suite_remain_scoped(self):
        store = read("src/workflow_wait_webhook.rs")
        self.assertIn("SELECT g.verifier,g.response_json", store)
        self.assertIn("credential.matches_verifier(stored)", store)
        self.assertIn("t.epoch=g.epoch", store)
        self.assertIn("let reply = db(store", read("src/workflow_webhook_http.rs"))
        ci = read(".github/workflows/phase-0.yml")
        self.assertIn("python3 tests/studio_phase244_form_deadlines_smoke.py --browser", ci)
        self.assertIn("python3 tests/studio_phase236_wait_webhook_smoke.py --browser", ci)


if __name__ == "__main__":
    unittest.main()
