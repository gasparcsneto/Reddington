"""Phase 163: a published request that is safe to send again.

The running check is `studio_phase163_published_idempotency_smoke.py`; this one needs no server.
"""
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase163ContractTests(unittest.TestCase):
    def test_the_callers_key_is_hashed_for_the_publication_and_never_stored_as_sent(self):
        apps = squash(read("src/published_apps.rs"))
        make = apps[apps.index("pubfnpublished_idempotency_key(app:&PublishedApp,key:&str)->Result<String>{"):]
        make = make[:make.index("Ok(stored)}")]
        self.assertIn("key.is_empty()||key.len()>MAX_IDEMPOTENCY_KEY_BYTES||!key.bytes().all(|byte|byte.is_ascii_graphic())", make)
        # The publication's own identity and its sign-in, each ended, then the key: never the slug.
        self.assertIn('forpartin["reddingtonpublishedidempotencyv1",&idempotency_domain(app),app.auth_env_var.as_deref().unwrap_or(""),]'
                      "{hash.update(part.as_bytes());hash.update([0]);}hash.update(key.as_bytes());", make)
        self.assertNotIn("slug", make)
        self.assertIn("stored.push_str(STORED_KEY_PREFIX);", make)
        self.assertIn('pubconstSTORED_KEY_PREFIX:&str="p:";', apps)
        self.assertIn('pubfnidempotency_domain(app:&PublishedApp)->String{format!("published:{}:{}",app.id,app.created_at)}', apps)
        submit = apps[apps.index("pubfnsubmit_published_request("):apps.index("pubconstIDEMPOTENCY_HEADER")]
        self.assertIn(".map(|key|published_idempotency_key(app,key)).transpose()?;", submit)
        self.assertIn("idempotency_key:stored,", submit)
        self.assertIn("self.submit_in_domain(request,&domain,now)?", submit)
        # A run that is named again keeps the source it was started from.
        self.assertIn("if!admission.reused{self.set_run_trigger_source(admission.run_id,source)?;}", submit)
        # An earlier run is looked for before the release gate is asked.
        self.assertLess(submit.index("SELECTrevisionFROMrunsWHEREworkflow_id=?1ANDidempotency_key=?2ANDidempotency_domain=?3"),
                        submit.index("self.published_revision(app)?"))

    def test_a_key_is_answered_only_in_the_domain_that_admitted_it(self):
        store = squash(read("src/sqlite.rs"))
        admit = store[store.index("fnsubmit_run("):store.index("pubfnsubmit_mcp(")]
        # An id where no domain is given, the publication's shape where one is, and never a domain without a key.
        self.assertIn("(None,None)=>true,(None,Some(_))=>false,(Some(key),None)=>valid_id(key),"
                      "(Some(key),Some(_))=>crate::published_apps::is_published_key(key),", admit)
        self.assertIn("ifheld.as_deref()!=domain{returnErr(Error::Conflict(", admit)
        self.assertLess(admit.index("ifheld.as_deref()!=domain{"), admit.index("reused:true"))
        self.assertIn('"UPDATErunsSETidempotency_domain=?2WHEREid=?1"', admit)
        self.assertLess(admit.index("UPDATErunsSETidempotency_domain"), admit.index("tx.commit()?;self.refresh_delegation_traces"))
        # Every other way of starting a run has no domain.
        self.assertEqual(store.count("self.submit_run(request,now,None,None,Some(domain),None)"), 1)
        legacy = store[store.index("pub(crate)fnsubmit_registered_trigger("):store.index("pubfnreplay_mcp(")]
        self.assertIn("self.submit_run(request,now,None,None,None,"
                      "Some(RunAdmission::Trigger(TriggerAdmission{source,live,registration,})),)", legacy)
        self.assertLess(admit.index("Self::publication_still_admitted(&tx,registration,admission.live)?;"),
                        admit.index("ifletSome(key)=&request.idempotency_key"))
        self.assertIn("crate::published_apps::migrate_idempotency(&tx)?;", store)
        apps = squash(read("src/published_apps.rs"))
        self.assertIn("WHEREworkflow_id=?1ANDidempotency_key=?2ANDidempotency_domain=?3", apps)
        self.assertNotIn("user_version", apps[apps.index("pub(crate)fnmigrate_idempotency("):apps.index("pubfnidempotency_domain(")])

    def test_the_endpoint_reads_the_header_and_marks_a_replay(self):
        api = squash(read("src/published_apps_api.rs"))
        self.assertIn("headers.get(reddington::published_apps::IDEMPOTENCY_HEADER)", api)
        # A header that is not text is an error, not "no key".
        self.assertIn('.map_err(|_|Error::Invalid("Idempotency-KeymustbevisibleASCIItext".into()))', api)
        self.assertIn("ifreplayed{response.headers_mut().insert(reddington::published_apps::REPLAYED_HEADER,", api)
        # The publication's key is checked before the idempotency key is looked at.
        run = api[api.index("asyncfnrun_published("):api.index("asyncfnchat_completions(")]
        self.assertLess(run.index("authorize_published_app(&app,authorization_header(&headers))"), run.index("idempotency_header(&headers)"))

    def test_the_run_api_takes_the_header_as_its_field(self):
        main = squash(read("src/main.rs"))
        submit = main[main.index("asyncfnsubmit("):main.index("asyncfnreplay(")]
        self.assertIn('headers.get("idempotency-key")', submit)
        self.assertIn("Some(named)ifnamed!=key=>{", submit)
        self.assertIn("_=>request.idempotency_key=Some(key.to_owned()),", submit)

    def test_the_document_and_the_studio_name_the_header(self):
        document = json.loads(read("src/openapi.json"))
        for path in ("/api/run/{slug}", "/api/runs"):
            named = [item for item in document["paths"][path]["post"]["parameters"] if item.get("name") == "Idempotency-Key"]
            self.assertEqual([(item["in"], item["required"]) for item in named], [("header", False)], path)
        self.assertIn("Idempotent-Replayed", document["paths"]["/api/run/{slug}"]["post"]["responses"]["200"]["headers"])
        self.assertIn('-H "Idempotency-Key: $(uuidgen)"', read("web/published-apps.js"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase163_published_idempotency_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A published request that is safe to send again (Phase 163)", read("CHANGELOG.md"))
        self.assertIn("## Phase 163: a published request that is safe to send again", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a published request sent again (Phase 163)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
