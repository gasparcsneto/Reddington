"""Phase 155: a response kept as a File Vault file, what is taken from the response and where it is wired.

The running check is `studio_phase155_http_response_file_smoke.py`; this one needs no server.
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


class Phase155ContractTests(unittest.TestCase):
    def test_the_binding_takes_a_name_and_nothing_else(self):
        source = read("src/workflow_http.rs")
        binding = source[source.index("pub struct ResponseFile {"):]
        binding = binding[:binding.index("\n}\n")]
        fields = [line.split("pub ")[1].split(":")[0] for line in binding.splitlines() if line.startswith("    pub ")]
        # No path and no folder: where the file goes is not the workflow's to say.
        self.assertEqual(fields, ["filename"])
        before = source[:source.index("pub struct ResponseFile {")]
        self.assertTrue(before.rstrip().endswith("#[serde(deny_unknown_fields)]"), before[-160:])
        self.assertIn("response_file cannot be kept page after page", source)
        self.assertIn("const MAX_RESPONSE_FILENAME: usize = 180;", source)

    def test_the_file_goes_to_the_workflows_workspace_under_a_file_name(self):
        source = read("src/workflow_http.rs")
        keep = squash(method_of(source, "    fn keep_response_file("))
        # It is told the workspace, and the file is held by a receipt until its step is settled.
        self.assertIn(".upload_held_file(workspace_id,&name,saved.content_type.as_deref(),&bytes,hold,)", keep)
        # No workspace stands in for one that cannot be read, for a file kept or a file sent.
        self.assertNotIn("DEFAULT_WORKSPACE", source)
        asked = squash(method_of(source, "    pub fn response_file_workspace("))
        self.assertIn("ifrequest.response_file.is_none(){returnOk(None);}", asked)
        self.assertIn("self.workflow_workspace_id(workflow_id).map(Some).map_err(", asked)
        self.assertIn("letname=kept_name(wanted,saved.suggested_filename.as_deref(),&request.url)?;", keep)
        # What the step is told of the file: nothing of its content, no path.
        told = keep[keep.index("Ok(json!({"):]
        for key in ('"file_id"', '"filename"', '"mime_type"', '"size_bytes"', '"sha256"', '"kind"'):
            self.assertIn(key, told)
        for key in ("safe_relpath", "extracted_text", "path"):
            self.assertNotIn(key, told)
        name = squash(body_of(source, "fn kept_name("))
        # The node's own name must be a file name; the other side's is only read as one.
        self.assertIn("ifletSome(name)=wanted{returnsanitize_filename(name).map_err(", name)
        self.assertIn(".and_then(|name|sanitize_filename(name).ok())", name)
        self.assertIn('.unwrap_or_else(||"response".into())', name)

    def test_the_temporary_file_is_private_and_removed(self):
        source = read("src/workflow_http.rs")
        made = squash(body_of(source, "impl TempBody {"))
        self.assertIn("std::fs::DirBuilder::new().mode(0o700).create(&folder)?;", made)
        self.assertIn(".create_new(true).mode(0o600).open(&path);", made)
        dropped = squash(body_of(source, "impl Drop for TempBody {"))
        self.assertIn("std::fs::remove_dir_all(&self.folder);", dropped)
        helper = read("integrations/http_request.py")
        keep = helper[helper.index("def keep("):helper.index("def apply_credential_auth(")]
        # The helper writes into the file it was given; it does not create one, nor follow a link.
        self.assertIn("os.open(path, os.O_WRONLY | os.O_NOFOLLOW | os.O_TRUNC)", keep)
        self.assertNotIn("O_CREAT", keep)
        self.assertIn("stat.S_ISREG(", keep)

    def test_only_a_success_is_kept_and_within_a_size(self):
        helper = read("integrations/http_request.py")
        self.assertIn("MAX_SAVE = 10 * 1024 * 1024", helper)
        self.assertIn("if save_to is not None and 200 <= status < 300:", helper)
        self.assertIn("kept = response.read(MAX_SAVE + 1)", helper)
        self.assertIn('return fail("HTTP response exceeds the file size limit")', helper)
        source = read("src/workflow_http.rs")
        self.assertIn('const HELPER_FILE_TOO_LARGE: &str = "HTTP response exceeds the file size limit";', source)
        self.assertIn('"response_file: the response is larger than the 10 MiB a File Vault file may be"', source)
        self.assertIn("pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;", read("src/workspace_files.rs"))
        # A name the response suggests is cut down to a file name by the helper too.
        name = helper[helper.index("def suggested_name("):helper.index("def keep(")]
        self.assertIn('ch.isalnum() or ch in "._- "', name)
        self.assertIn('.rsplit("/", 1)[-1]', name)

    def test_the_file_is_stored_and_its_step_settled_in_one_call(self):
        worker = squash(read("src/main.rs"))
        # Where the file will go is settled with the request, before it leaves.
        self.assertIn("letworkspace=s.response_file_workspace(&view.workflow_id,&request)?;Ok((request,workspace,scope))", worker)
        self.assertLess(worker.index("letworkspace=s.response_file_workspace(&view.workflow_id,&request)?"),
                        worker.index("dispatch_http_page(&store,&claim,&request,scope.as_deref(),1)"))
        self.assertIn("s.settle_kept_response(&held,&request,&saved,workspace.as_deref(),response,now_ms(),)", worker)
        # A step that is no longer this worker's stored nothing and is not settled here.
        self.assertIn("Err(error)ifmatches!(error.0,model::Error::StaleLease)=>{Ok(None)}", worker)
        source = read("src/workflow_http.rs")
        then = squash(method_of(source, "    pub fn keep_response_then<T>("))
        leased = then.index("crate::sqlite::valid_lease(&self.connection,claim,now)?;")
        same = then.index("ifcurrent!=workspace_id{returnErr(refused(")
        stored = then.index("self.keep_response_file(workspace_id,request,saved,&hold)?;")
        settled = then.index("matchsettle(self,file){")
        self.assertTrue(leased < same < stored < settled)
        self.assertIn("Err(error)=>{self.take_back_held_files(workspace_id,&id);Err(error)}", then)
        settle = squash(method_of(source, "    pub fn settle_kept_response("))
        self.assertIn("ExecutionQueue::finish(store,claim,&output,now)", settle)
        # A name the node asks for is checked as the request is prepared.
        prepared = squash(body_of(source, "pub fn resolve_request("))
        self.assertIn('filled.validate()?;', prepared)
        self.assertIn('kept_name(filled.filename.as_deref(),None,"")?;', prepared)
        self.assertIn('pub const FILE_ERROR: &str = "response_file";', source)
        reason = body_of(source, "pub fn preparing_reason(")
        self.assertIn("Error::Invalid(message) if message.starts_with(FILE_ERROR) => Some(message.clone()),", reason)
        applied = squash(body_of(source, "pub fn apply_kept_response("))
        self.assertIn('input.insert("file_id".into(),id.clone());', applied)
        self.assertIn('input.insert("file".into(),file);', applied)

    def test_the_editor(self):
        page = read("web/index.html")
        block = page[page.index('<details id="http-response-file"'):]
        block = block[:block.index("</details>")]
        for mark in ('id="http-keep-file"', 'id="http-keep-name"', "<summary>Response file</summary>"):
            self.assertIn(mark, block)
        fields = page[page.index('<section id="http-fields"'):]
        self.assertLess(fields.index('id="http-pagination"'), fields.index('id="http-response-file"'))
        self.assertLess(fields.index('id="http-response-file"'), fields.index('id="http-node-trace"'))
        editor = read("web/editor.js")
        self.assertIn("next.response_file = keepName ? { filename: keepName } : {}", editor)
        self.assertIn("byId('http-keep-file').checked = Boolean(binding.response_file)", editor)
        self.assertIn("'http-keep-name',", read("web/expression-picker.js"))
        self.assertIn("byId('http-keep-file').checked = false", read("web/curl-import.js"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase155_http_response_file_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A response kept as a file (Phase 155)", read("CHANGELOG.md"))
        self.assertIn("## Phase 155: a response kept as a file", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a response kept as a file (Phase 155)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 155: `response_file`", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
