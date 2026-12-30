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
        # The workspace is the one the caller was let into, and the workflow must still be in it:
        # no workspace stands in for one that cannot be read.
        self.assertIn("ifself.workflow_workspace_id(workflow_id)?!=workspace_id{returnErr(Error::Conflict(crate::studio_triggers::WEBHOOK_CHANGED.into(),));}", keep)
        self.assertNotIn("DEFAULT_WORKSPACE", source)
        # Each file is held by a receipt until its run is queued.
        self.assertIn("self.upload_held_file(&kept.workspace_id,&file.filename,file.content_type.as_deref(),&file.bytes,&hold,)", keep)
        discard = squash(method_of(source, "    pub fn discard_webhook_files("))
        self.assertIn("self.take_back_held_files(&kept.workspace_id,&kept.file_ids);", discard)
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

    def test_the_webhook_is_checked_again_once_its_body_was_read(self):
        api = squash(read("src/studio_triggers_api.rs"))
        # In the call that stores and prepares, before either.
        checked = api.index("store.webhook_still_admitted(&path,&let_in,&options,&workspace)?;")
        stored = api.index("store.keep_webhook_files(&workflow_id,&workspace,fields,files)?")
        prepared = api.index("store.prepare_webhook_test_call(")
        self.assertTrue(checked < stored < prepared)
        self.assertIn('Error::Conflict(message)ifmessage==WEBHOOK_CHANGED=>json_error(StatusCode::CONFLICT,"changed",', api)
        # The workspace is read as the caller is let in.
        self.assertIn("letworkspace=store.workflow_workspace_id(&registration.workflow_id)?;Ok((registration,options,workspace))", api)
        still = squash(method_of(read("src/studio_triggers.rs"), "    pub fn webhook_still_admitted("))
        for same in ("now.id==admitted.id", "now.workflow_id==admitted.workflow_id", "now.node_id==admitted.node_id",
                     "now.http_method==admitted.http_method", "now.auth_env_var==admitted.auth_env_var",
                     "self.webhook_options(&now).map_err(|_|changed())?==*options",
                     "self.workflow_workspace_id(&now.workflow_id).map_err(|_|changed())?==workspace_id"):
            self.assertIn(same, still)

    def test_a_json_body_cannot_name_a_file_either(self):
        api = squash(read("src/studio_triggers_api.rs"))
        self.assertIn("ifoptions.files{without_reserved(read)}else{read}", api)
        source = squash(body_of(read("src/webhook_files.rs"), "pub fn without_reserved("))
        self.assertIn("Value::Object(fields)=>with_stored(fields,Vec::new()),", source)

    def test_files_are_held_by_a_receipt_until_a_run_has_them(self):
        receipts = read("src/file_receipts.rs")
        self.assertIn("pub const GRACE_MS: i64 = 10 * 60 * 1_000;", receipts)
        # The table is made where it is missing; the database's version does not move.
        migrate = body_of(receipts, "pub(crate) fn migrate(")
        self.assertIn("CREATE TABLE IF NOT EXISTS file_receipts(", migrate)
        self.assertNotIn("user_version", migrate)
        self.assertIn("crate::file_receipts::migrate(&tx)?;", read("src/sqlite.rs"))
        # A file's row and its receipt are one transaction; bytes without a row are removed.
        vault = squash(method_of(read("src/workspace_files.rs"), "    fn store_workspace_file("))
        opened = vault.index("lettx=self.connection.transaction()?;")
        receipt = vault.index("crate::file_receipts::write(&tx,&id,&workspace_id,hold,created_at)?;")
        committed = vault.index("tx.commit()?;")
        self.assertTrue(opened < receipt < committed)
        self.assertIn("ifletErr(error)=written{let_=fs::remove_file(&path);returnErr(error);}", vault)
        # The call that queues the run lets its receipts go.
        api = squash(read("src/studio_triggers_api.rs"))
        self.assertIn("letlive=prepared.live;", api)
        admission = squash(body_of(read("src/studio_triggers_api.rs"), "async fn submit_prepared("))
        self.assertIn("ifregistration.publication_revision.is_some()", admission)
        release = admission.index("let_=store.release_file_receipts(&held);Ok(run_id)")
        self.assertLess(admission.index("store.submit_published_trigger(&registration,input,live,started)?"), release)
        self.assertLess(admission.index("store.submit_trigger_run(&workflow_id,input,&source,live,started)?"), release)
        self.assertIn("prepared.held_files=kept.file_ids.clone();", api)
        # Only a file that still has its receipt is taken back.
        back = squash(method_of(receipts, "    pub fn take_back_held_files("))
        self.assertIn("if!held{continue;}", back)
        # The janitor settles what waited too long, at start and with every pass.
        janitor = squash(read("src/token_streams.rs"))
        self.assertIn("s.recover_held_files(now_ms(),reddington::file_receipts::GRACE_MS)", janitor)

    def test_only_so_many_calls_with_files_are_read_at_once(self):
        guard = read("src/ops_guard.rs")
        self.assertIn('("REDDINGTON_WEBHOOK_FILES_AT_ONCE", 1, 64),', guard)
        self.assertIn("webhook_files_at_once: 4,", guard)
        api = squash(read("src/studio_triggers_api.rs"))
        self.assertIn("Room::take(reddington::ops_guard::limits().webhook_files_at_once)", api)
        self.assertIn('StatusCode::TOO_MANY_REQUESTS,"busy",', api)
        # Room is taken only for a caller who would be let in, and before the body is read.
        taken = api.index("Room::take(")
        self.assertLess(api.index("&&would_admit(&registration,&options,&headers,caller,test){matchRoom::take("), taken + 1)
        self.assertLess(taken, api.index("letbody=matchread_body("))
        self.assertIn("REDDINGTON_WEBHOOK_FILES_AT_ONCE", read(".env.example"))
        self.assertIn("REDDINGTON_WEBHOOK_FILES_AT_ONCE", read("docs/OPERATIONAL_PROTECTION.md"))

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
        self.assertIn("python3 tests/studio_phase156_held_files_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Files on a webhook (Phase 156)", read("CHANGELOG.md"))
        self.assertIn("## Phase 156: files on a webhook", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of files on a webhook (Phase 156)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 156 (`src/webhook_files.rs`)", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
