"""Phase 154: form bodies of the HTTP node, what they may send and where they are wired.

The running check is `studio_phase154_http_form_body_smoke.py`; this one needs no server.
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
    return rest[:rest.index("\n}\n") + 3] if "\n}\n" in rest else rest


class Phase154ContractTests(unittest.TestCase):
    def test_the_limits(self):
        source = read("src/workflow_http.rs")
        for line in ("const MAX_FORM_FIELDS: usize = 32;", "pub(crate) const MAX_PARTS: usize = 16;",
                     "const MAX_PART_FILES: usize = 4;",
                     "pub const MAX_PARTS_BYTES: u64 = crate::workspace_files::MAX_FILE_BYTES as u64;"):
            self.assertIn(line, source)
        helper = read("integrations/http_request.py")
        self.assertIn("MAX_PARTS = 16", helper)
        self.assertIn("MAX_PARTS_BYTES = 10 * 1024 * 1024", helper)
        self.assertIn("pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;", read("src/workspace_files.rs"))

    def test_a_part_never_names_a_path(self):
        source = read("src/workflow_http.rs")
        part = source[source.index("pub struct FormPart {"):]
        part = part[:part.index("\n}\n")]
        # What a workflow can say of a part: no path, and unknown fields are refused.
        fields = [line.split("pub ")[1].split(":")[0] for line in part.splitlines() if line.startswith("    pub ")]
        self.assertEqual(fields, ["name", "value", "file_id", "filename", "content_type"])
        before = source[:source.index("pub struct FormPart {")]
        self.assertTrue(before.rstrip().endswith("#[serde(deny_unknown_fields)]"), before[-120:])
        # The path is found by the store, in the workspace of the workflow.
        finder = squash(body_of(source, "    fn find_part_files("))
        self.assertIn("self.workflow_workspace_id(workflow_id)", finder)
        self.assertIn(".workspace_file_path(&file.file_id,Some(&workspace_id))", finder)
        self.assertIn("iftotal>MAX_PARTS_BYTES{", finder)
        vault = read("src/workspace_files.rs")
        lookup = vault[vault.index("pub fn workspace_file_path("):]
        lookup = lookup[:lookup.index("\n    }\n")]
        self.assertIn("let file = self.workspace_file(id, workspace_id)?;", lookup)
        self.assertIn("safe_join(&self.files_root, &file.safe_relpath)?", lookup)

    def test_names_cannot_write_headers(self):
        source = read("src/workflow_http.rs")
        self.assertIn("valid_text(text, limit, false) && !text.contains(['\"', '\\\\'])", source)
        checks = body_of(source, "    pub(crate) fn validate(&self) -> Result<()> {")
        self.assertIn("!header_safe(&self.name, MAX_PART_NAME)", checks)
        self.assertIn("!header_safe(filename, MAX_PART_FILENAME)", checks)
        self.assertIn("!media_type(content_type)", checks)
        helper = read("integrations/http_request.py")
        build = helper[helper.index("def build_multipart("):helper.index("def apply_credential_auth(")]
        # The helper checks again what it writes between quotes, and reads regular files without following a link.
        for mark in ('quotable(part.get("name"), 128)', "quotable(filename, 180)", "quotable(content_type, 100)",
                     "os.O_RDONLY | os.O_NOFOLLOW", "stat.S_ISREG(", "secrets.token_hex(16)"):
            self.assertIn(mark, build)
        self.assertIn('return fail("a multipart form sets its own Content-Type")', helper)

    def test_form_values_are_encoded_after_they_are_filled_in(self):
        source = read("src/workflow_http.rs")
        resolve = body_of(source, "pub fn resolve_request(")
        filled = resolve.index("let value = interpolate(value, vars, input)?;")
        encoded = resolve.index('fields.push(format!("{}={}", urlencoding(name), urlencoding(&value)));')
        self.assertLess(filled, encoded)
        self.assertIn('"application/x-www-form-urlencoded".into()', resolve)
        self.assertIn("HTTP nodes accept one body: body_json, body_text, body_form or body_multipart", source)

    def test_only_a_file_problem_is_told_to_the_run(self):
        source = read("src/workflow_http.rs")
        self.assertIn('pub const PART_ERROR: &str = "body_multipart";', source)
        reason = body_of(source, "pub fn preparing_reason(")
        self.assertIn("Error::Invalid(message) if message.starts_with(PART_ERROR) => Some(message.clone()),", reason)
        self.assertIn("_ => None,", reason)
        self.assertIn("reddington::workflow_http::preparing_reason(&error.0),", read("src/main.rs"))

    def test_the_editor_and_the_import(self):
        page = read("web/index.html")
        block = page[page.index('<details id="http-forms"'):]
        block = block[:block.index("</details>")]
        for mark in ('id="http-body-form"', 'id="http-body-multipart"', "<summary>Form body</summary>"):
            self.assertIn(mark, block)
        fields = page[page.index('<section id="http-fields"'):]
        self.assertLess(fields.index('id="http-body-text"'), fields.index('id="http-forms"'))
        self.assertLess(fields.index('id="http-forms"'), fields.index('id="http-auth-env"'))
        editor = read("web/editor.js")
        self.assertIn("else if (hasForm) next.body_form = bodyForm", editor)
        self.assertIn("else if (hasParts) next.body_multipart = bodyParts", editor)
        # A form beside another body is said to the user, not dropped.
        self.assertIn("if (filled.length > 1 && (hasForm || hasParts)) {", editor)
        picker = read("web/expression-picker.js")
        self.assertIn("'http-body-form',", picker)
        self.assertIn("'http-body-multipart',", picker)
        self.assertIn("byId('http-body-multipart').value = parts.length ? JSON.stringify(parts, null, 2) : ''", read("web/curl-import.js"))
        curl = read("src/curl_import.rs")
        self.assertIn("a file of the computer the command ran on is not imported", curl)
        self.assertNotIn("an HTTP node does not send multipart forms", curl)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase154_http_form_body_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Form bodies in the HTTP node (Phase 154)", read("CHANGELOG.md"))
        self.assertIn("## Phase 154: form bodies in the HTTP node", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of form bodies in the HTTP node (Phase 154)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 154: `body_form`", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
