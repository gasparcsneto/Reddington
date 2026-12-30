"""Preserve the cumulative deadline and worker permission fences."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class HttpBatchContract(unittest.TestCase):
    def test_batch_timeout_and_lease_path(self):
        main = (ROOT / "src/main.rs").read_text()
        function = main.split("async fn settle_http_items(", 1)[1].split("async fn settle_claim(", 1)[0]
        self.assertIn("timeout_ms.min(remaining)", function)
        self.assertIn("prepare_item_http(&held, &input, now_ms())", function)
        http = (ROOT / "src/workflow_http.rs").read_text()
        prepare = http.split("pub fn prepare_item_http(", 1)[1].split("fn prepare_http_scoped(", 1)[0]
        self.assertIn("valid_lease(&self.connection, claim, now)", prepare)
        self.assertIn("authorize_llm_dispatch(claim.run_id", prepare)

    def test_server_evidence_is_in_ci(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase212_http_batch_smoke.py", ci)


if __name__ == "__main__":
    unittest.main()
