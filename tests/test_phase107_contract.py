"""Contract checks: API keys for programs."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]\nmod tests {")] if "#[cfg(test)]\nmod tests {" in text else text


class Phase107ContractTests(unittest.TestCase):
    def test_a_key_is_an_entry_of_the_sign_in_file_with_only_its_hash(self):
        identity = code("src/identity.rs")
        config = identity[identity.index("struct KeyConfig {"):identity.index("pub const MAX_KEY_DAYS")]
        # Dates only: nothing of the key itself is part of what is stored about it.
        self.assertEqual(re.findall(r"^\s+(\w+): ", config, re.M), ["created_ms", "expires_ms"])
        self.assertIn("pub const MAX_KEY_DAYS: u64 = 3_650;", identity)
        entry = identity[identity.index("fn new_entry("):identity.index("pub fn write_member_entry(")]
        self.assertIn('"token_sha256": verifier', entry)
        self.assertNotIn('"token": token, "entry": {"token"', entry)
        # An old sign-in file has no such field and still reads.
        account = identity[identity.index("struct AccountConfig {"):identity.index("struct Session {")]
        self.assertIn("#[serde(default)]\n    api_key: Option<KeyConfig>,", account)

    def test_a_key_is_never_an_owner_or_a_profile(self):
        identity = code("src/identity.rs")
        loading = identity[identity.index("fn from_accounts("):identity.index("fn session(&self")]
        self.assertIn("!matches!(role, Role::Editor | Role::Viewer)", loading)
        writer = identity[identity.index("fn write_key_entry_at("):identity.index("fn write_entry_at(")]
        self.assertIn('if !matches!(role, "editor" | "viewer") {', writer)
        self.assertIn("create the owner first", writer)
        edit = identity[identity.index("pub fn edit_member("):]
        self.assertIn('!entries[index]["api_key"].is_null() && !matches!(role, "editor" | "viewer")', edit)

    def test_a_key_opens_its_session_under_the_members_and_does_not_sign_in(self):
        identity = code("src/identity.rs")
        opening = identity[identity.index("fn key_session("):identity.index("fn issue(")]
        # The members are held from the look-up until the session exists, as for a sign-in,
        # so a removal cannot slip in between.
        self.assertLess(opening.index("self.accounts.read()"), opening.index("self.sessions.lock()"))
        self.assertIn("account.api_key.is_some() && bool::from(proof.ct_eq(&account.verifier))", opening)
        self.assertIn("Some(at) if at <= wall_ms => return None,", opening)
        self.assertIn(".min(TTL)", opening)
        sign_in = identity[identity.index("fn sign_in("):identity.index("fn adopt(")]
        self.assertIn("account.api_key.is_some() || !bool::from(proof.ct_eq(&account.verifier))", sign_in)
        adopt = identity[identity.index("fn adopt("):identity.index("fn live_owner(")]
        self.assertIn("|| next.api_key != account.api_key", adopt)

    def test_the_command_only_writes_to_the_file_and_the_studio_lists_keys(self):
        main = read("src/main.rs")
        command = main[main.index('if command == "api-key"'):main.index('[command, id, role] if command == "auth-entry"')]
        self.assertIn("identity::write_key_entry(id, role, days)", command)
        self.assertIn("end with --write", command)
        self.assertNotIn("new_member_entry", command)
        feed = read("web/audit-feed.js")
        self.assertIn("member.api_key ? ['editor', 'viewer'] : ['owner', 'editor', 'viewer']", feed)
        self.assertIn("API key", feed)
        self.assertIn("reddington api-key <name> <editor|viewer> [--days N] --write", feed)
        # No route makes a key: the access API still only lists, reloads, changes a role and removes.
        api = read("src/access_api.rs")
        self.assertNotIn("write_key_entry", api)
        self.assertNotIn("new_member_entry", api)

    def test_it_is_documented_and_in_ci(self):
        self.assertIn("python3 tests/studio_phase107_api_keys_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### API keys for programs (Phase 107)", read("CHANGELOG.md"))
        self.assertIn("## Phase 107: API keys for programs", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of API keys (Phase 107)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 107: API keys with a role", read("docs/PARITY_MATRIX.md"))
        # A session lasts what the code says.
        self.assertIn("const TTL: Duration = Duration::from_secs(1_800);", code("src/identity.rs"))
        self.assertNotIn("a session lasts one", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
