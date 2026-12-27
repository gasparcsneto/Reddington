"""Contract checks: Import cURL in the HTTP node."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase101ContractTests(unittest.TestCase):
    def test_what_is_handed_back_is_validated_like_a_saved_node(self):
        reader = read("src/curl_import.rs")
        body = reader[reader.index("pub fn import(command: &str) -> Result<Value> {"):reader.index("#[cfg(test)]")]
        # The binding is built without a credential of its own and validated before it is returned.
        self.assertIn("auth_env_var: None,", body)
        self.assertIn("credential_profile_id: None,", body)
        self.assertIn("allow_private_hosts: false,", body)
        self.assertLess(body.index("binding.validate()?;"), body.index('"http": binding,'))

    def test_credentials_are_named_and_never_carried(self):
        reader = read("src/curl_import.rs")
        apply = reader[reader.index("fn apply(&mut self, option: Opt, shown: &str, value: Option<String>)"):reader.index("/// Unquoted `|`")]
        # The value of -u, --oauth2-bearer and -b is dropped where it is read.
        for option, name in (("Opt::User", '"-u"'), ("Opt::Bearer", '"--oauth2-bearer"'), ("Opt::Cookie", '"Cookie"')):
            arm = apply[apply.index(option + " => {"):]
            arm = arm[:arm.index("}") + 1]
            self.assertIn(f'self.leave_out(', arm)
            self.assertIn(name, arm)
            self.assertNotIn("value", arm)
        self.assertIn("if secret_name(name) || secret_value(value) {", reader)
        self.assertIn("let secret = secret_name(name) || secret_value(value);", reader)
        self.assertIn('read.leave_out("url", "user and password in the address", "credential");', reader)
        # An error is fixed text, or names an option or one of four method names:
        # nothing else of what was pasted is put into a message.
        code = reader[:reader.index("#[cfg(test)]")]
        messages = re.findall(r'Error::Invalid\(format!\(\s*"([^"]*)"', code)
        self.assertEqual(len(messages), 4, messages)
        for message in messages:
            self.assertLessEqual(set(re.findall(r"\{(\w*)\}", message)), {"option", "shown", "name"}, message)
        self.assertIn('"HEAD" | "OPTIONS" | "TRACE" | "CONNECT" => {', code)
        self.assertIn("let plain = option.len() <= 30", code)

    def test_an_unknown_option_is_refused_not_guessed(self):
        reader = read("src/curl_import.rs")
        self.assertIn('let option = long(name).ok_or_else(|| unknown(&format!("--{name}")))?;', reader)
        self.assertIn("let option = short(letters[at]).ok_or_else(|| unknown(&shown))?;", reader)
        self.assertIn("pub const MAX_COMMAND: usize = 65_536;", reader)

    def test_the_route_stores_nothing_and_is_an_editors(self):
        api = read("src/integrations_hub_api.rs")
        handler = api[api.index("async fn import_curl("):api.index("// --- n8n ---")]
        self.assertNotIn("State(store)", handler)
        self.assertNotIn("db(", handler)
        self.assertIn("operator(&access, &identity)?;", handler)
        self.assertIn("reddington::curl_import::import(command)?", handler)
        self.assertIn('"/api/integrations/curl/import",', api)
        self.assertIn('("/api/integrations/curl", Viewer, Editor),', read("src/access_roles.rs"))

    def test_the_page_part(self):
        page = read("web/curl-import.js")
        # The pasted text is cleared once it is imported.
        done = page[page.index("const read = await request('/api/integrations/curl/import', { command })"):]
        self.assertLess(done.index("commit()"), done.index("box.value = ''"))
        # The node's credential and its private-host choice are not fields an import sets.
        fill = page[page.index("function fill(http) {"):page.index("button.addEventListener(")]
        self.assertNotIn("http-auth-env", fill)
        self.assertNotIn("http-credential-profile", fill)
        self.assertNotIn("http-allow-private", fill)
        html = read("web/index.html")
        block = html[html.index('<details id="http-curl"'):html.index("</details>", html.index('<details id="http-curl"'))]
        self.assertIn('autocomplete="off"', block)
        self.assertLess(html.index('<section id="http-fields" hidden>'), html.index('<details id="http-curl"'))
        # Inside the node's parameters, not in the header.
        self.assertNotIn("http-curl", html[:html.index("</header>")])
        editor = read("web/editor.js")
        self.assertIn("curlNode = curlImport({ request, commit: () => storeInspector(), message })", editor)
        self.assertIn("curlNode?.reset(node.id)", editor)
        self.assertIn('include_str!("../web/curl-import.js"),', read("src/main.rs"))

    def test_wiring(self):
        self.assertIn("pub mod curl_import;", read("src/lib.rs"))
        self.assertIn("python3 tests/studio_phase101_curl_import_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 101)", read("CHANGELOG.md"))
        self.assertIn("## Phase 101: Import cURL in the HTTP node", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of Import cURL (Phase 101)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("`src/curl_import.rs`", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
