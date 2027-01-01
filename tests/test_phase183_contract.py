"""Phase 183: a thread asks its own model for a name.

The running check is `studio_phase183_thread_title_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    """Without spaces and line breaks, so a reformatting does not change what is compared."""
    return "".join(text.split())


def body_of(source, start):
    rest = source[source.index(start):]
    return rest[:rest.index("\n}\n") + 3]


class Phase183ContractTests(unittest.TestCase):
    def test_the_route_asks_the_model_outside_the_store(self):
        api = read("src/studio_chat_api.rs")
        self.assertIn('"/api/chat/sessions/{id}/title/suggest"', api)
        body = squash(body_of(api, "async fn suggest_title("))
        self.assertTrue(body.index("operator(&access,&identity)?;") < body.index("db(store.clone()"))
        self.assertIn("ifprovider.kind==ProviderKind::Acp{returnErr(Error::Conflict(", body)
        self.assertIn("if!provider.enabled{returnErr(Error::Conflict(", body)
        # Read under the lock, asked outside it, written under it.
        read_end = body.index(".await?;")
        called = body.index("workflow_model::dispatch_short(&request,TITLE_MAX_TOKENS).await")
        stored = body.index("store.accept_suggested_title(&asked_with,&title)")
        self.assertTrue(read_end < called < stored)
        # Whoever lost access while the model answered changes nothing.
        self.assertTrue(called < body.index("if!access.active(){returnErr(Error::Forbidden.into());}") < stored)
        self.assertEqual(body.count("dispatch"), 1)

    def test_nothing_is_asked_before_the_server_let_it(self):
        """One at a time, a few a minute, of a local model, and nothing that looks like a secret."""
        api = read("src/studio_chat_api.rs")
        self.assertIn("const TITLE_MAX_TOKENS: u32 = 256;", api)
        body = squash(body_of(api, "async fn suggest_title("))
        entered = body.index("letSome(turn)=GATE.enter(&id,Instant::now())else{")
        local = body.index("ifprovider.locality!=Locality::Local{returnErr(Error::Conflict(")
        secret = body.index("ifcontains_secret_material(&prompt){returnErr(Error::Conflict(")
        counted = body.index("ifletErr(wait)=turn.call(Instant::now()){")
        self.assertTrue(entered < local < secret < counted < body.index("dispatch_short("))
        # The other calls of the product are asked for no shorter answer than before.
        model = squash(read("src/workflow_model.rs"))
        self.assertEqual(model.count("helper_command(request,true,None)?"), 1)
        self.assertEqual(model.count("ask_once(request,None).await"), 1)
        callers = [path.name for path in (ROOT / "src").rglob("*.rs") if "dispatch_short(" in path.read_text()]
        self.assertEqual(sorted(callers), ["studio_chat_api.rs", "workflow_model.rs"])

    def test_a_rename_meanwhile_is_kept(self):
        source = read("src/studio_chat.rs")
        accept = squash(body_of(source, "pub fn accept_suggested_title("))
        self.assertIn("WHEREid=?3ANDworkspace_id=?4ANDtitle_revision=?5ANDtitle=?6", accept)
        self.assertIn("title_revision=title_revision+1", accept)
        self.assertIn("ifchanged!=1{", accept)
        self.assertNotIn("update_chat_session(", accept)
        patch = squash(body_of(source, "pub fn update_chat_session("))
        self.assertIn("title_revision=title_revision+(?2ISNOTNULL)", patch)

    def test_the_button(self):
        page = read("web/cloudroom-chat.js")
        self.assertIn("`/api/chat/sessions/${session.id}/title/suggest`, {}, 'POST'", page)
        self.assertIn("suggest.textContent = 'Suggest name'", page)
        # Not offered where there is no model to ask, and never sent on its own.
        offered = page[page.index("actions.append(rename)"):page.index("actions.append(pin, persona, remove)")]
        self.assertIn("if (asksLocalModel(session)) {", offered)
        self.assertIn("return !isHarness(session) && chatProviders().find(item => item.id === id)?.locality === 'local'", page)
        self.assertEqual(page.count("suggestTitle("), 2)
        self.assertNotIn("Suggest name", read("web/index.html"))

    def test_it_is_documented_and_run_in_ci(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn("python3 tests/studio_phase183_thread_title_smoke.py", steps)
        self.assertIn("python3 tests/studio_phase183_thread_title_smoke.py --browser", steps)
        self.assertIn("### A thread asks its local model for a name (Phase 183)", read("CHANGELOG.md"))
        limits = read("docs/RELEASE_READINESS.md")
        self.assertIn("### Limits of a suggested thread name (Phase 183)", limits)
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 183: a thread asks its local model for a name"),
                        guide.index("## Phase 182: a webhook answered with a file of the File Vault"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines()
                   if line.startswith("| Automatic thread naming and purpose line |"))
        self.assertIn("Phase 183", row)


if __name__ == "__main__":
    unittest.main()
