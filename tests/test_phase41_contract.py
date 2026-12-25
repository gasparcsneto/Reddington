"""Contract checks for optional sign-in roles and the audit actor."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase41ContractTests(unittest.TestCase):
    def test_roles_are_enforced_in_one_place_and_closed_by_default(self):
        roles = (ROOT / "src" / "access_roles.rs").read_text()
        self.assertIn("SCHEMA_VERSION: i64 = 57", roles)
        self.assertRegex(roles, r"\.map_or\(\s*Owner,")
        identity = (ROOT / "src" / "identity.rs").read_text()
        self.assertRegex(identity, r"access_roles::required_role\(")
        self.assertRegex(identity, r"map_or\(\s*StudioRole::Owner,")
        self.assertIn('#[serde(alias = "owner")]', identity)
        # Approving effects stays with the owner even though editors are Studio members.
        scope = identity[identity.index("pub fn approval_scope"):]
        self.assertIn("self.operator_session()", scope[:300])
        strict = identity[identity.index("fn operator_session"):identity.index("pub fn authenticated_operator")]
        self.assertIn("Role::Operator", strict)

    def test_every_policy_prefix_is_a_real_route(self):
        roles = (ROOT / "src" / "access_roles.rs").read_text()
        table = roles[roles.index("const POLICY"):roles.index("];", roles.index("const POLICY"))]
        prefixes = re.findall(r'\(\s*"(/api/[^"]+)",\s*\w+,\s*\w+,?\s*\)', table)
        self.assertGreater(len(prefixes), 40)
        self.assertEqual(len(prefixes), len(set(prefixes)), "a prefix is listed twice")
        routes = set()
        for source in (ROOT / "src").glob("*.rs"):
            routes.update(re.findall(r'"(/api/[^"]*)"', source.read_text()))
        for prefix in prefixes:
            self.assertTrue(any(route == prefix or route.startswith(prefix + "/") for route in routes),
                            f"{prefix} matches no route")
        # Sensitive surfaces are deliberately absent, so they need the owner.
        for closed in ("/api/audit", "/api/mcp", "/api/agents", "/api/memory", "/api/skills"):
            self.assertNotIn(f'("{closed}",', table)

    def test_audit_events_carry_the_actor(self):
        audit = (ROOT / "src" / "studio_audit.rs").read_text()
        self.assertIn("pub actor: String", audit)
        self.assertIn("created_at,actor,actor_role", audit)
        main = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("REQUEST_ACTOR", main)
        self.assertIn("connection.set_audit_actor(actor)", main)
        self.assertIn("access_api::routes()", main)
        self.assertIn('command == "auth-entry"', main)

    def test_studio_reflects_the_role_and_ci_covers_the_phase(self):
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("request('/api/access')", editor)
        self.assertIn("document.body.dataset.role", editor)
        self.assertIn('body[data-role="viewer"] #save', (ROOT / "web" / "style.css").read_text())
        self.assertIn("event.actor", (ROOT / "web" / "audit-feed.js").read_text())
        ci = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase41_access_roles_smoke.py", ci)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 41 optional sign-in roles and audit actor", guide)


if __name__ == "__main__":
    unittest.main()
