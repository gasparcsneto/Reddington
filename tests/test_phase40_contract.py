"""Contract checks for channel gateways and the multi-worker queue."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase40ContractTests(unittest.TestCase):
    def test_gateway_routes_exist_and_inbound_is_the_only_public_one(self):
        api = (ROOT / "src" / "channel_gateways_api.rs").read_text()
        for route in ("/api/channels", "/api/channels/{id}", "/api/channels/{id}/messages", "/api/channels/{id}/send",
                      "/api/channels/{id}/routine-deliveries", "/api/channels/{id}/inbound"):
            self.assertIn(f'"{route}"', api)
        public = api[api.index("pub fn public_routes"):api.index("fn operator")]
        self.assertEqual(public.count(".route("), 1)
        self.assertIn("/inbound", public)
        self.assertIn("channels::verify(", api)
        main = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("channel_gateways_api::public_routes()", main)
        self.assertIn("channel_gateways_api::routes()", main)
        self.assertIn("channel_gateways_api::supervise(", main)

    def test_gateways_store_environment_variable_names_only(self):
        module = (ROOT / "src" / "channel_gateways.rs").read_text()
        self.assertIn("SCHEMA_VERSION: i64 = 56", module)
        table = module[module.index("CREATE TABLE IF NOT EXISTS channel_gateways"):]
        table = table[:table.index(");")]
        self.assertIn("token_env TEXT NOT NULL", table)
        self.assertIn("secret_env TEXT NOT NULL", table)
        for column in ("token TEXT", "secret TEXT", "api_key", "password"):
            self.assertNotIn(column, table)
        self.assertIn("valid_env_name(name)", module)
        # Verification compares in constant time and Slack requests are replay-bounded.
        self.assertIn("ct_eq", module)
        self.assertIn("SLACK_SKEW_S", module)
        self.assertIn("x-telegram-bot-api-secret-token", module)

    def test_worker_pool_is_configurable_and_reports_metrics(self):
        workers = (ROOT / "src" / "queue_workers.rs").read_text()
        for name in ("HEARTBEAT_MS", "DEAD_AFTER_MS", "MAX_WORKERS", "peak_concurrency", "lease_recoveries"):
            self.assertIn(name, workers)
        main = (ROOT / "src" / "main.rs").read_text()
        self.assertIn('"REDDINGTON_WORKERS"', main)
        self.assertIn("SignalKind::terminate()", main)
        self.assertIn("worker_stopped", main)
        self.assertIn("queue_health", (ROOT / "src" / "studio_system.rs").read_text())
        self.assertIn("DEAD_WORKER_LEASE", (ROOT / "src" / "sqlite.rs").read_text())

    def test_studio_ui_and_ci_cover_the_phase(self):
        hub = (ROOT / "web" / "integrations-hub.js").read_text()
        self.assertIn("channelSection(channels)", hub)
        self.assertIn("/api/channels", hub)
        self.assertIn("report.queue", (ROOT / "web" / "system-health.js").read_text())
        # The header stays as the redesign left it: channels live in the Explorer.
        self.assertNotIn("channel", (ROOT / "web" / "index.html").read_text().split("</header>")[0].lower())
        ci = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase40_channels_workers_smoke.py", ci)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 40 channel gateways and worker pool", guide)


if __name__ == "__main__":
    unittest.main()
