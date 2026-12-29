"""Phase 182: a `respond` step answers a webhook with a file of the File Vault.

The running check is `studio_phase182_respond_file_smoke.py`; this one needs no server.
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


class Phase182ContractTests(unittest.TestCase):
    def test_a_file_reply_names_its_file_and_carries_no_bytes(self):
        response = read("src/webhook_response.rs")
        built = squash(body_of(response, "pub fn build_file("))
        self.assertIn("letid=interpolate(file_id,vars,input)?;letid=id.trim();", built)
        self.assertIn("if!crate::model::valid_id(id){returnErr(Error::Invalid(NO_FILE_ID.into()));}", built)
        self.assertIn('response["file"]=json!({"id":id,"inline":inline});', built)
        self.assertIn("build(status,ResponseType::File,headers,None,vars,input)?", built)
        read_back = squash(body_of(response, "pub fn reply_from("))
        # A file reply that names no file is no reply; 204 and 304 carry nothing.
        self.assertIn('letnamed=response.get("file")?.as_object()?;', read_back)
        self.assertIn(".filter(|id|crate::model::valid_id(id))?;", read_back)
        self.assertIn("body:Vec::new(),file:(!bodiless).then(||ReplyFile{id:id.to_owned(),inline,}),", read_back)

    def test_only_a_few_types_are_shown_in_place(self):
        response = read("src/webhook_response.rs")
        shown = response[response.index("const SHOWN_IN_PLACE"):]
        shown = squash(shown[:shown.index("];")])
        self.assertEqual(
            shown,
            'constSHOWN_IN_PLACE:[&str;6]=["image/png","image/jpeg","image/gif","image/webp","application/pdf","text/plain",')
        headers = squash(body_of(response, "pub fn file_headers("))
        self.assertIn("letshown=inline&&SHOWN_IN_PLACE.contains(&kind.as_str());", headers)
        self.assertIn('if shown{"inline"}else{"attachment"}'.replace(" ", ""), headers)
        self.assertIn("_=>OCTET_STREAM.to_owned(),", headers)

    def test_the_step_refuses_an_id_the_caller_wrote_and_a_file_that_is_not_there(self):
        transform = read("src/workflow_transform.rs")
        claim = squash(body_of(transform, "    pub fn execute_transform_claim("))
        looked = "ifletSome(file_id)=crate::webhook_response::file_of(&output){"
        self.assertIn(looked, claim)
        after = claim[claim.index(looked):]
        caller = "ifcrate::webhook_response::named_by_caller(&view.input,&file_id){returnself.fail_with_reason(claim,crate::ports::Failure::InvalidOutput,RESPOND_FILE_FROM_CALLER,now,);}"
        there = ".workflow_workspace_id(&view.workflow_id).and_then(|workspace|self.workspace_file(&file_id,Some(&workspace)));"
        self.assertIn(caller, after)
        self.assertIn(there, after)
        self.assertIn("ifthere.is_err(){returnself.fail_with_reason(claim,crate::ports::Failure::InvalidOutput,RESPOND_FILE_MISSING,now,);}", after)
        # Both before the step is finished, and outside the branch a planned step skips.
        self.assertLess(after.index(caller), after.index(there))
        self.assertLess(after.index(there), after.index("self.finish(claim,&output,now)"))
        self.assertNotIn("}elseifletSome(file_id)", claim)
        named = squash(body_of(read("src/webhook_response.rs"), "pub fn named_by_caller("))
        self.assertIn('run_input.get("webhook").is_some_and(|request|holds(request,id))', named)
        self.assertIn("Value::String(text)=>text.trim()==id,", named)

    def test_the_file_fields_are_checked_when_saved(self):
        transform = read("src/workflow_transform.rs")
        validate = squash(body_of(transform, "    pub fn validate(&self)"))
        first = "if(self.file_id.is_some()||self.file_inline.is_some())&&!(self.operation==TransformOp::Respond&&self.content_type==Some(ResponseType::File)){returnErr(Error::Invalid(FILE_FIELDS_ELSEWHERE.into()));}"
        self.assertTrue(validate.startswith("pubfnvalidate(&self)->Result<()>{" + first), validate[:400])
        flow = squash(transform[transform.index("fn validate_flow_operation("):][:4000])
        self.assertIn("ifself.content_type==Some(ResponseType::File){", flow)
        self.assertIn("ifself.template.is_some()||self.value_path.is_some(){returnErr(Error::Invalid(RESPOND_FILE_ALONE.into()));}", flow)
        self.assertIn("valid_text(id,MAX_FILE_ID_TEMPLATE,false)&&!contains_secret_material(id)", flow)

    def test_the_file_is_read_from_the_triggers_workspace_when_the_reply_is_sent(self):
        api = read("src/studio_triggers_api.rs")
        send = squash(body_of(api, "async fn send_reply("))
        self.assertIn("letSome(file)=reply.file.take()else{returnreply_response(reply);};", send)
        self.assertIn("store.workspace_file_bytes(&id,Some(&workspace_id))", send)
        self.assertIn('"code":"response_file_missing"', send)
        self.assertIn("file_headers(&stored.filename,&stored.mime_type,file.inline)", send)
        # The file's own headers are set after the step's.
        self.assertLess(send.index("letmutresponse=reply_response(reply);"), send.index("header::CONTENT_DISPOSITION"))
        answer = squash(body_of(api, "async fn step_answer("))
        self.assertIn("letworkspace_id=prepared.registration.workspace_id.clone();", answer)
        self.assertIn("returnsend_reply(store,workspace_id,run_id,reply).await;", answer)
        self.assertNotIn("returnreply_response(reply);", answer)

    def test_the_editor(self):
        page = read("web/index.html")
        select = page[page.index('<select id="transform-content-type">'):]
        select = select[:select.index("</select>")]
        self.assertIn('<option value="file">a file from the File Vault</option>', select)
        fields = page[page.index('id="transform-file-fields"'):]
        fields = fields[:fields.index("</label>")]
        self.assertIn('data-transform-ops="respond"', fields)
        self.assertIn('<input id="transform-file-id" maxlength="256"', fields)
        self.assertIn('<input id="transform-file-inline" type="checkbox">', fields)
        self.assertIn("its id cannot be one the caller wrote in the request", fields)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("transform-file", header)
        editor = read("web/editor.js")
        self.assertIn("byId('transform-file-fields').hidden = !file", editor)
        self.assertIn("next.file_id = file", editor)
        self.assertIn("if (byId('transform-file-inline').checked) next.file_inline = true", editor)
        self.assertIn("byId('transform-file-id').value = binding.file_id ?? ''", editor)
        self.assertIn("const body = asFile ? '' : byId('transform-template').value", editor)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase182_respond_file_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A webhook answered with a file of the File Vault (Phase 182)", read("CHANGELOG.md"))
        limits = read("docs/RELEASE_READINESS.md")
        section = " ".join(limits[limits.index("### Limits of answering a webhook with a file (Phase 182)"):
                                  limits.index("### Limits of a cron line's seconds field (Phase 181)")].split())
        # What the guard is not, and what was not checked.
        self.assertIn("It does not catch one put together from parts", section)
        self.assertIn("not a proof", section)
        self.assertIn("was not checked", section)
        self.assertIn("No signed-token (JWT) response and no error object", section)
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 182: a webhook answered with a file of the File Vault"),
                        guide.index("## Phase 181: a cron line may begin with a seconds field"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines()
                   if line.startswith("| Compare Datasets, Stop And Error, Respond to Webhook |"))
        # Still partial: what is left is written in the row.
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 182", row)
        self.assertIn("No JWT response, no error object", row)
        self.assertNotIn("No binary file", row)


if __name__ == "__main__":
    unittest.main()
