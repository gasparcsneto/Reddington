"""Contract checks for rented compute on the owner's provider account."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


def source(name):
    return (ROOT / "src" / name).read_text()


def body(text, start):
    text = text[text.index(start):]
    return text[:text.index("\n}\n")]


def method(text, start):
    text = text[text.index(start):]
    return text[:text.index("\n    }\n")]


class Phase55ContractTests(unittest.TestCase):
    def test_a_provider_holds_a_name_and_no_key(self):
        rental = source("compute_rental.rs")
        table = rental[rental.index("CREATE TABLE IF NOT EXISTS compute_providers("):rental.index("CREATE TABLE IF NOT EXISTS compute_rentals(")]
        self.assertIn("api_key_env TEXT NOT NULL", table)
        for column in ("api_key TEXT", "secret", "token", "password"):
            self.assertNotIn(column, table)
        for struct in ("pub struct ProviderDraft", "pub struct Manifest", "pub struct Operation"):
            self.assertTrue(rental[:rental.index(struct)].rstrip().endswith("#[serde(deny_unknown_fields)]"), struct)
        # The key is read where the status is shown and nowhere else in the server: the helper applies it.
        self.assertEqual(rental.count("std::env::var(&api_key_env)"), 1)
        self.assertNotIn("std::env::var", source("compute_rental_api.rs"))
        request = body(rental, "fn request(")
        self.assertIn("env_var_name: provider.api_key_env.clone()", request)
        self.assertIn("auth_env_var: None", request)
        self.assertIn("contains_secret_material(&text)", method(rental, "pub fn validate(&self, allow_private_hosts: bool)"))

    def test_both_ceilings_are_required_and_count_the_start_allowance(self):
        rental = source("compute_rental.rs")
        draft = body(rental, "pub struct ProviderDraft {")
        self.assertIn("pub max_session_usd: f64,", draft)
        self.assertIn("pub max_month_usd: f64,", draft)
        worst = body(rental, "pub fn worst_cost(")
        self.assertIn("start_minutes()", worst)
        approve = method(rental, "pub fn approve_compute_rental(")
        self.assertIn("let cost = worst_cost(&provider, minutes);", approve)
        self.assertIn("cost > provider.max_session_usd", approve)
        self.assertIn("provider.month_usd + cost > provider.max_month_usd", approve)
        # The ceilings are checked before the row that stands for the instance exists.
        self.assertLess(approve.index("provider.month_usd + cost > provider.max_month_usd"), approve.index("INSERT INTO compute_rentals"))
        self.assertRegex(rental, r"CREATE UNIQUE INDEX IF NOT EXISTS compute_rentals_one_live\s+ON compute_rentals\(workspace_id,provider_id\) WHERE status IN \('creating','running','destroying'\)")

    def test_only_a_persons_approval_reaches_the_provider(self):
        api = source("compute_rental_api.rs")
        self.assertEqual(api.count("store.approve_compute_rental("), 1)
        approve = body(api, "async fn approve(")
        self.assertIn("operator(&access, &identity)?", approve)
        self.assertLess(approve.index("(quoted - body.accept_usd).abs() > 0.005"), approve.index("store.approve_compute_rental("))
        # The create call is made by the task an approval starts, or by the janitor resuming one.
        self.assertEqual(api.count("rental::create("), 1)
        self.assertIn("rental::create(", body(api, "async fn start("))
        # One by the approval (under the approver's name), one by the janitor.
        self.assertEqual(api.count("crate::spawn_as_caller(drive("), 1)
        self.assertEqual(api.count("tokio::spawn(drive("), 1)
        self.assertEqual(api.count("drive("), 3)
        for name in ("agent_runtime.rs", "agent_tools.rs"):
            text = source(name)
            for needle in ("approve_compute_rental", "compute_rental::create", "start_compute_rental"):
                self.assertNotIn(needle, text, name)
        # Outside the rental path nothing opens a session on a provider's host.
        hosts = source("compute_api.rs")
        self.assertEqual(hosts.count("not_rented(&store, &workspace"), 3)
        self.assertIn("not_rented(&store, &workspace, &body.host_id).await?", body(hosts, "async fn grant("))
        rental = source("compute_rental.rs")
        self.assertEqual(rental.count("self.grant_compute_session("), 1)
        self.assertIn("self.grant_compute_session(", method(rental, "pub fn start_compute_rental("))
        self.assertEqual(api.count("store.start_compute_rental("), 1)

    def test_what_the_provider_reports_is_checked_before_ssh(self):
        api = source("compute_rental_api.rs")
        start = body(api, "async fn start(")
        self.assertIn("price > rented.hourly_usd * 1.001", start)
        self.assertLess(start.index("rental::address_allowed("), start.index("open(store, id, &host, &address, port)"))
        rental = source("compute_rental.rs")
        allowed = body(rental, "pub fn address_allowed(")
        self.assertIn("compute::valid_host(address)", allowed)
        self.assertIn("host_is_private(address)", allowed)
        self.assertIn(".filter(|id| valid_instance_id(id))", body(rental, "pub async fn create("))

    def test_an_instance_is_destroyed_with_its_session_and_until_confirmed(self):
        hosts = source("compute_api.rs")
        finish = body(hosts, "pub(crate) async fn finish(")
        self.assertIn("crate::compute_rental_api::after_session(", finish)
        self.assertLess(finish.index("Finishing::hold("), finish.index("store.end_compute_session("))
        api = source("compute_rental_api.rs")
        settle = body(api, "pub(crate) async fn settle(")
        self.assertIn("rental::destroy(", settle)
        self.assertIn("store.note_compute_rental_attempt(", settle)
        rental = source("compute_rental.rs")
        destroy = body(rental, "pub async fn destroy(")
        # An accepted destroy is not a confirmed one.
        self.assertIn("matches!(status(provider, rental).await?, Instance::Gone)", destroy)
        sweep = body(api, "pub(crate) async fn sweep(")
        for needle in ("store.open_compute_rentals(", "crate::compute_api::finishing(", "settle(store, id).await"):
            self.assertIn(needle, sweep)
        self.assertIn("crate::compute_rental_api::sweep(&store).await", source("token_streams.rs"))
        stop = body(api, "async fn stop(")
        self.assertIn("rented.instance_id.is_none() && driving(id)", stop)

    def test_a_redirect_does_not_carry_a_credential_elsewhere(self):
        helper = (ROOT / "integrations" / "http_request.py").read_text()
        self.assertIn("class Redirects(urllib.request.HTTPRedirectHandler)", helper)
        self.assertIn("guarded_opener(Redirects(secret_headers, allow_private), allow_private=allow_private)", helper)
        self.assertNotIn("urllib.request.urlopen(", helper)
        self.assertIn('secret_headers.add(str(credential_auth.get("header_name") or "Authorization").lower())', helper)

    def test_routes_roles_schema_and_ci(self):
        roles = source("access_roles.rs")
        self.assertIn('("/api/compute/rentals", Viewer, Editor)', roles)
        self.assertNotIn('"/api/compute/providers"', roles.split("#[cfg(test)]")[0])  # owner, by the /api/compute rule
        self.assertIn(".merge(compute_rental_api::routes())", source("main.rs"))
        self.assertIn("pub const SCHEMA_VERSION: i64 = 64;", source("compute_rental.rs"))
        self.assertIn("crate::compute_rental::migrate(&tx)?", source("sqlite.rs"))
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase55_gpu_rental_smoke.py", workflow)
        self.assertLess(workflow.index("sudo mkdir -p /run/sshd"), workflow.index("studio_phase55_gpu_rental_smoke.py"))

    def test_the_studio_section_and_the_documents(self):
        hub = (ROOT / "web" / "integrations-hub.js").read_text()
        self.assertIn("rentalSection(compute, rented)", hub)
        self.assertIn("get(scoped('/api/compute/providers'))", hub)
        section = hub[hub.index("function rentalSection("):hub.index("function packageSection(")]
        # The card is read from the server and its amount sent back; nothing is rented above a ceiling.
        self.assertLess(section.index("/quote?minutes="), section.index("globalThis.confirm"))
        self.assertLess(section.index("if (!card.within_ceilings)"), section.index("globalThis.confirm"))
        self.assertIn("accept_usd: card.max_usd", section)
        self.assertIn("DESTROY NOT CONFIRMED", section)
        self.assertIsNone(re.search(r"type: 'password'", section))
        self.assertNotIn("rental", (ROOT / "web" / "index.html").read_text().split("<main", 1)[0].lower())
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 55 GPU rental on your own provider account", guide)
        protection = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        self.assertIn("## 12. GPU rental on the owner's provider account (Phase 55)", protection)
        self.assertIn("No real provider was called", protection)
        self.assertIn("GPU_PROVIDER_API_KEY", (ROOT / ".env.example").read_text())
        self.assertIn("SQLite `user_version` is 64", (ROOT / "CHANGELOG.md").read_text())


if __name__ == "__main__":
    unittest.main()
