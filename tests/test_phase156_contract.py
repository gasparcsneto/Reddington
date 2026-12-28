"""Phase 156: files on a webhook, who may send them and what the run is handed.

The running check is `studio_phase156_webhook_files_smoke.py`; this one needs no server.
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


def method_of(source, start):
    rest = source[source.index(start):]
    return rest[:rest.index("\n    }\n") + 7]


class Phase156ContractTests(unittest.TestCase):
    def test_the_limits(self):
        source = read("src/webhook_files.rs")
        for line in ("pub const MAX_FILES: usize = 4;", "pub const MAX_PARTS: usize = 32;",
                     "pub const MAX_FIELD_BYTES: usize = 16 * 1024;", "pub const MAX_FIELDS_BYTES: usize = 16 * 1024;",
                     "pub const BODY_LIMIT: usize = MAX_FILE_BYTES + 2 * 1024 * 1024;",
                     "pub const PLAIN_BODY_LIMIT: usize = 64 * 1024;"):
            self.assertIn(line, source)
        self.assertIn("pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;", read("src/workspace_files.rs"))

    def test_files_need_a_caller_who_is_known(self):
        options = squash(method_of(read("src/webhook_options.rs"), "    pub fn validate(&self, has_secret: bool)"))
        self.assertIn("ifself.files{", options)
        self.assertIn("if!has_secret&&self.allowed_ips.is_empty(){", options)
        self.assertIn("ifself.raw_body{", options)
        api = read("src/studio_triggers_api.rs")
        admit = squash(body_of(api, "fn would_admit("))
        # The three checks that come before a large body is read.
        self.assertIn("(registration.enabled||test)", admit)
        self.assertIn("options.allows_address(address)", admit)
        self.assertIn("authorize_webhook(", admit)
        reads = squash(body_of(api, "async fn read_body("))
        self.assertIn("ifmethod==Method::GET{returnOk(Bytes::new());}", reads)
        self.assertIn("letlimit=if!options.files{PLAIN_BODY_LIMIT}elseifwould_admit(registration,options,headers,caller,test){BODY_LIMIT}else{returnOk(Bytes::new());};", reads)
        self.assertIn("axum::body::to_bytes(body,limit)", reads)

    def test_a_caller_cannot_name_a_file(self):
        source = read("src/webhook_files.rs")
        self.assertIn('pub const RESERVED: [&str; 2] = ["attachments", "file_id"];', source)
        stored = squash(body_of(source, "pub fn with_stored("))
        # Whatever the caller sent under those names goes first; then the server's own, if any file was stored.
        self.assertLess(stored.index("forkeyinRESERVED{fields.remove(key);}"), stored.index('fields.insert("file_id".into(),first.clone());'))
        self.assertIn("if RESERVED.contains(&name.as_str()) {", source)
        name = squash(body_of(source, "fn file_name("))
        self.assertIn('sanitize_filename(&last).unwrap_or_else(|_|"upload".into())', name)

    def test_files_go_to_the_workflows_workspace_and_are_taken_back(self):
        source = read("src/webhook_files.rs")
        keep = squash(method_of(source, "    pub fn keep_webhook_files("))
        self.assertIn("self.workflow_workspace_id(workflow_id)", keep)
        self.assertIn("self.upload_workspace_file(Some(&kept.workspace_id),&file.filename,file.content_type.as_deref(),&file.bytes,)", keep)
        # A file that cannot be stored takes the earlier ones of the call with it.
        self.assertIn("Err(error)=>{self.discard_webhook_files(&kept);", keep)
        # The text fields are read as any webhook body is (credentials blanked out).
        self.assertIn("crate::studio_triggers::parse_body(&encoded)", keep)
        for key in ('"field"', '"file_id"', '"filename"', '"mime_type"', '"size_bytes"', '"sha256"', '"kind"'):
            self.assertIn(key, keep)
        for key in ("safe_relpath", "extracted_text"):
            self.assertNotIn(key, keep)
        api = squash(read("src/studio_triggers_api.rs"))
        # No run, no file: a failed preparation, a test call nobody listens for, a run that did not begin.
        self.assertIn("Err(error)=>{store.discard_webhook_files(&kept);Err(error)}", api)
        self.assertIn("if!listeners().take(&trigger_id,received,now){discard_files(&store,kept).await;", api)
        self.assertIn("ifresponse.extensions().get::<RunStarted>().is_none(){discard_files(&files_store,kept).await;}", api)

    def test_only_a_webhook_with_the_option_reads_files(self):
        api = squash(read("src/studio_triggers_api.rs"))
        self.assertIn("letfiles=ifoptions.files{", api)
        self.assertIn('returnjson_error(StatusCode::BAD_REQUEST,"invalid_form",&error.to_string());', api)
        source = read("src/webhook_files.rs")
        plain = squash(body_of(source, "pub fn read("))
        for kind in ('kind.starts_with("text/")', 'kind.contains("json")', 'kind.contains("xml")',
                     'kind=="application/x-www-form-urlencoded"', "body.is_empty()", "kind.is_empty()"):
            self.assertIn(kind, plain)
        self.assertIn("pub mod webhook_files;", read("src/lib.rs"))

    def test_the_editor(self):
        page = read("web/index.html")
        options = page[page.index('id="trigger-webhook-options"'):]
        options = options[:options.index("</section>")]
        self.assertLess(options.index('id="trigger-raw-body"'), options.index('id="trigger-accept-files"'))
        editor = read("web/editor.js")
        self.assertIn("byId('trigger-accept-files').checked = binding.options?.files === true", editor)
        self.assertIn("options.files = true", editor)
        self.assertIn("if (!secret && !options.allowed_ips) throw new Error(", editor)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase156_webhook_files_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Files on a webhook (Phase 156)", read("CHANGELOG.md"))
        self.assertIn("## Phase 156: files on a webhook", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of files on a webhook (Phase 156)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 156 (`src/webhook_files.rs`)", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
