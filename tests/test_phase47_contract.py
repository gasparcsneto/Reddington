"""Contract checks for managing sign-in members while the server runs."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase47ContractTests(unittest.TestCase):
    def test_member_routes_are_owner_only_and_never_return_tokens(self):
        api = (ROOT / "src" / "access_api.rs").read_text()
        for route in ("/api/access/members/reload", "/api/access/members/{id}"):
            self.assertIn(f'"{route}"', api)
        # The owner check lives with the change itself, under its lock, so the two cannot drift apart.
        identity = (ROOT / "src" / "identity.rs").read_text()
        live_owner = identity[identity.index("    fn live_owner("):identity.index("    pub fn reload_members")]
        self.assertIn("session.principal.role != Role::Operator || !session.active(", live_owner)
        for function in ("    pub fn reload_members(", "    pub fn edit_member("):
            body = identity[identity.index(function):]
            self.assertLess(body.index(".editing"), body.index("self.live_owner(access)?"), function)
            self.assertLess(body.index("self.live_owner(access)?"), body.index("auth_file"), function)
        self.assertIn("members.reload_members(&access,", api)
        self.assertIn("identity.edit_member(&access,", api)
        # No handler mints or returns a sign-in token.
        self.assertNotIn("new_member_entry", api)
        self.assertNotIn("write_member_entry", api)
        self.assertNotIn("token", api.lower().replace("tokens never", ""))
        roles = (ROOT / "src" / "access_roles.rs").read_text()
        self.assertRegex(roles, r'\("/api/access/members",\s*Owner,\s*Owner\)')

    def test_edits_are_checked_before_the_file_or_memory_changes(self):
        identity = (ROOT / "src" / "identity.rs").read_text()
        adopt = identity[identity.index("    fn adopt("):identity.index("    fn live_owner(")]
        self.assertLess(adopt.index("Self::from_accounts(configs)?"), adopt.index("commit(&change)"))
        self.assertLess(adopt.index("you must remain an owner"), adopt.index("commit(&change)"))
        self.assertLess(adopt.index("commit(&change)"), adopt.index("*current = next_accounts"))
        self.assertIn("session.revoked.store(true", adopt)
        edit = identity[identity.index("    pub fn edit_member("):]
        self.assertIn("if id == actor", edit[:500])
        write = identity[identity.index("fn write_auth_file("):identity.index("fn parse_entries(")]
        self.assertIn("options.mode(0o600)", write)
        self.assertIn("std::fs::rename(&temp, path)", write)
        self.assertIn("create_new(true)", write)

    def test_cli_studio_ci_and_docs(self):
        main = (ROOT / "src" / "main.rs").read_text()
        self.assertRegex(main, r'command == "auth-entry" && flag == "--write"')
        feed = (ROOT / "web" / "audit-feed.js").read_text()
        for needle in ("/api/access/members/reload", "'PATCH'", "'DELETE'", "Confirm remove", "auth-entry"):
            self.assertIn(needle, feed)
        self.assertNotIn("confirm(", feed.replace("Confirm remove", ""))
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase47_members_smoke.py", workflow)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 47 manage members without a restart", guide)


if __name__ == "__main__":
    unittest.main()
