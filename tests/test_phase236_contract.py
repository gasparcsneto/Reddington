"""Keep wait capability admission tied to the same persistent wait transition."""

import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class WaitWebhookContract(unittest.TestCase):
    def test_live_capability_is_checked_inside_the_resume_transaction(self):
        store = (ROOT / "src/workflow_wait_webhook.rs").read_text()
        delivery = store[store.index("pub fn deliver_wait_webhook("):]
        statements = (
            "let tx = self.write()?;",
            "let now = clock();",
            "authorize(&tx, run, node, credential, now)?;",
            "resume_wait_in_transaction(&tx, run, node, Some(event), now)?;",
            "SET state='consumed'",
            "tx.commit()?;",
        )
        order = [delivery.index(statement) for statement in statements]
        self.assertEqual(order, sorted(order))
        self.assertIn("t.epoch=g.epoch", store)
        self.assertIn("g.workspace_id=COALESCE(w.workspace_id,'default')", store)
        self.assertIn("t.wake_ms IS NULL", store)
        self.assertIn("revoke_wait_webhooks_on_workspace_change", store)
        self.assertIn("DELETE FROM wait_webhook_grants", store)

    def test_api_and_browser_acceptance_are_registered(self):
        api = json.loads((ROOT / "src/openapi.json").read_text())["paths"]
        self.assertIn("put", api["/api/runs/{id}/waits/{node_id}/webhook-grant"])
        self.assertIn("204", api["/api/webhooks/local/v1/waits/{id}/{node_id}"]["post"]["responses"])
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase236_wait_webhook_smoke.py --browser", ci)
        self.assertIn("node --input-type=module --check < web/wait-webhook.js", ci)
