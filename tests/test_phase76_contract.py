"""Contract checks: webhook options."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase76ContractTests(unittest.TestCase):
    def test_options_are_webhook_only_and_gated_by_schema(self):
        nodes = read("src/workflow_nodes.rs")
        self.assertIn("pub options: Option<crate::webhook_options::WebhookOptions>,", nodes)
        self.assertIn("options.validate(self.secret_env.is_some())", nodes)
        model = read("src/model.rs")
        newest = int(re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", model).group(1))
        self.assertGreaterEqual(newest, 30)
        self.assertIn("if binding.options.is_some()\n                        && expected_version < crate::webhook_options::IR_VERSION", model)
        options = read("src/webhook_options.rs")
        self.assertIn("pub const IR_VERSION: u32 = 30;", options)
        self.assertIn("#[serde(deny_unknown_fields)]", options)

    def test_tokens_are_verified_before_they_are_read(self):
        options = read("src/webhook_options.rs")
        claims = options[options.index("pub fn jwt_claims("):]
        claims = claims[:claims.index("\n}\n")]
        # Only HS256; the signature is compared in constant time before the claims are parsed.
        self.assertIn('Some("HS256")', claims)
        self.assertIn("ct_eq", claims)
        self.assertLess(claims.index('!= Some("HS256")'), claims.index("ct_eq"))
        self.assertLess(claims.index("ct_eq"), claims.index("let claims: Map<String, Value>"))
        self.assertIn('time("exp")?.is_some_and(|until| until <= now_s)', claims)
        basic = options[options.index("pub fn basic_matches("):options.index("pub fn jwt_claims(")]
        self.assertIn("tokens_match", basic)

    def test_a_page_elsewhere_reaches_only_a_webhook_that_lists_it(self):
        main = read("src/main.rs")
        foreign = main[main.index("fn foreign_webhook_call("):main.index("async fn local_guard(")]
        self.assertIn("if !trigger_webhook_path(path) || !headers.contains_key(\"origin\") {\n        return false;", foreign)
        only = main[main.index("fn trigger_webhook_path("):main.index("fn foreign_webhook_call(")]
        self.assertIn('path.starts_with("/api/webhooks/")', only)
        self.assertIn("!path.starts_with(workflow_webhook_http::DELIVERY_PREFIX)", only)
        # Two handlers share the prefix: the triggers' and the local workflow webhooks'.
        # A third must be kept apart in `trigger_webhook_path` before it is added here.
        local = read("src/workflow_webhook_http.rs")
        self.assertIn('pub(crate) const DELIVERY_PREFIX: &str = "/api/webhooks/local/v1/";', local)
        self.assertIn('.route(&format!("{DELIVERY_PREFIX}{{endpoint}}"), post(deliver))', local)
        under = []
        for source in sorted((ROOT / "src").glob("*.rs")):
            lines = source.read_text().splitlines()
            for at, line in enumerate(lines):
                if ".route(" not in line:
                    continue
                # The path is on the line of `.route(` or, when wrapped, on the next.
                path = line + (lines[at + 1] if line.rstrip().endswith(".route(") else "")
                if "/api/webhooks" in path or "DELIVERY_PREFIX" in path:
                    under.append(source.name)
        self.assertEqual(under, ["studio_triggers_api.rs", "workflow_webhook_http.rs", "workflow_webhook_http.rs"])
        self.assertIn('"/api/webhooks/local/v1/waits/{id}/{node_id}"', local)
        wait = local[local.index("async fn deliver_wait("):local.index("fn wait_rejection(")]
        self.assertLess(wait.index("check_peer(&request)?;"), wait.index("read_event("))
        self.assertLess(wait.index("crate::trusted_origin(request.headers())"), wait.index("read_event("))
        api = read("src/studio_triggers_api.rs")
        admitted = api[api.index("async fn admitted("):api.index("fn with_origin(")]
        self.assertIn("Err(_) if caller.foreign => return Err(origin_refused()),", admitted)
        self.assertIn("if caller.foreign && allow.is_none() {\n        return Err(origin_refused());", admitted)
        # Every delivery and the preflight go through it before anything else.
        for name in ("async fn preflight(", "async fn deliver_webhook("):
            body = api[api.index(name):]
            body = body[:body.index("\n}\n")]
            self.assertIn("admitted(&store, &path, &headers", body, name)
        self.assertIn(".options(preflight)", api)
        self.assertEqual(api.count("extensions.get::<crate::ForeignOrigin>()"), 1)

    def test_addresses_are_checked_before_the_sign_in(self):
        api = read("src/studio_triggers_api.rs")
        deliver = api[api.index("async fn deliver_admitted("):]
        self.assertLess(deliver.index("options.allows_address(address)"), deliver.index("authorize_webhook("))
        self.assertIn('record_rejected(store, registration, "address not allowed", None)', deliver)
        self.assertIn("header::WWW_AUTHENTICATE", deliver)
        self.assertNotIn("x-forwarded-for", api.lower())

    def test_the_editor_writes_options_only_when_set(self):
        editor = read("web/editor.js")
        self.assertIn("if (Object.keys(options).length) trigger.options = options", editor)
        self.assertIn("if (trigger.options) bumpSchema(30)", editor)
        page = read("web/index.html")
        for field in ("trigger-auth", "trigger-allowed-ips", "trigger-allowed-origins", "trigger-raw-body"):
            self.assertIn(f'id="{field}"', page)
            self.assertIn(f"'{field}'", editor)
        # Inside the trigger's own fields: nothing was added to the header.
        fields = page[page.index('<section id="trigger-fields"'):page.index('<section id="trigger-runtime-fields"')]
        self.assertIn('id="trigger-webhook-options" hidden', fields)

    def test_wiring(self):
        self.assertIn("pub mod webhook_options;", read("src/lib.rs"))
        self.assertIn("python3 tests/studio_phase76_webhook_options_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 76)", read("CHANGELOG.md"))
        self.assertIn("## Phase 76", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the webhook options (Phase 76)", read("docs/RELEASE_READINESS.md"))
        manifest = read("Cargo.toml")
        for crate in ("jsonwebtoken", "base64", "ipnet", "cidr"):
            self.assertNotIn(f"\n{crate}", manifest, crate)


if __name__ == "__main__":
    unittest.main()
