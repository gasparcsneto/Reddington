"""Phase 165: a workflow document fetched from an address, to read and then import.

The running check is `studio_phase165_fetch_workflow_url_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase165ContractTests(unittest.TestCase):
    def test_the_download_is_the_guarded_one_and_sends_no_credential(self):
        hub = squash(read("src/integrations_hub.rs"))
        fetch = hub[hub.index("pubasyncfnfetch_document(url:&str,what:&str,max_bytes:usize)->Result<Value>{"):]
        fetch = fetch[:fetch.index("//Plugins")]
        self.assertIn("crate::workflow_http::enforce_host_policy(url,allow_private)?;", fetch)
        self.assertIn('"allow_private_hosts":allow_private,"max_response":max_bytes,', fetch)
        self.assertIn('"headers":{"Accept":"application/json,application/yaml,*/*"}', fetch)
        self.assertIn(".env_clear()", fetch)
        # Half a document is refused, not handed on.
        self.assertIn('ifreply.get("truncated")==Some(&json!(true)){returnErr(failed("theanswerexceedsthesizelimit"));}', fetch)

    def test_fetching_writes_nothing_and_needs_an_editor(self):
        api = squash(read("src/workflow_resilience_api.rs"))
        handler = api[api.index("asyncfnfetch_workflow_url("):]
        handler = handler[:handler.index("Ok(Json(FetchedWorkflow{bundle}))") + 40]
        self.assertIn("operator(&access,&identity)?;", handler)
        # No store is taken: the handler cannot write.
        self.assertNotIn("State(store)", handler)
        self.assertNotIn("db(", handler)
        self.assertIn("MAX_FETCHED_WORKFLOW_BYTES", handler)
        self.assertIn("constMAX_FETCHED_WORKFLOW_BYTES:usize=256*1024;", api)

    def test_what_is_fetched_passes_the_checks_of_every_import(self):
        resilience = squash(read("src/workflow_resilience.rs"))
        reader = resilience[resilience.index("pubfnbundle_from_fetched(answer:Value)->Result<WorkflowBundle>{"):]
        reader = reader[:reader.index("pubfnvalidate_node(")]
        self.assertIn("check_import(&workflow)?;", reader)
        # A parse failure is not passed on: it could quote what was fetched.
        self.assertIn("serde_json::from_value(value).map_err(|_|not_a_workflow())?", reader)
        self.assertNotIn("{error}", reader)

    def test_the_studio_shows_it_before_importing(self):
        page = read("web/index.html")
        self.assertIn('id="workflow-import-url"', page)
        self.assertIn('<button id="workflow-io-fetch" type="button">Fetch from address</button>', page)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("workflow-io-fetch", header)
        editor = read("web/editor.js")
        handler = editor[editor.index("byId('workflow-io-fetch').onclick"):editor.index("byId('workflow-io-import').onclick")]
        self.assertIn("byId('workflow-import-json').value = JSON.stringify(fetched.bundle, null, 2)", handler)
        # Fetching does not import.
        self.assertNotIn("importWorkflow", handler)
        self.assertNotIn("useDocument", handler)
        self.assertIn("return request('/api/workflows/fetch-url', { url })", read("web/workflow-templates.js"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase165_fetch_workflow_url_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A workflow fetched from an address (Phase 165)", read("CHANGELOG.md"))
        self.assertIn("## Phase 165: a workflow fetched from an address", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a workflow fetched from an address (Phase 165)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
