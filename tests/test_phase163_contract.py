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
    def test_the_callers_key_is_hashed_with_the_slug_and_never_stored_as_sent(self):
        apps = squash(read("src/published_apps.rs"))
        make = apps[apps.index("pubfnpublished_idempotency_key(slug:&str,key:&str)->Result<String>{"):]
        make = make[:make.index("#[cfg(test)]")]
        self.assertIn("key.is_empty()||key.len()>MAX_IDEMPOTENCY_KEY_BYTES||!key.bytes().all(|byte|byte.is_ascii_graphic())", make)
        self.assertIn("hash.update(slug.as_bytes());hash.update([0]);hash.update(key.as_bytes());", make)
        self.assertIn('stored.push_str("pub-");', make)
        submit = apps[apps.index("pubfnsubmit_published_request("):apps.index("pubconstIDEMPOTENCY_HEADER")]
        self.assertIn(".map(|key|published_idempotency_key(&app.slug,key)).transpose()?;", submit)
        self.assertIn("idempotency_key:stored,", submit)
        # A run that is named again keeps the source it was started from.
        self.assertIn("if!admission.reused{self.set_run_trigger_source(admission.run_id,source)?;}", submit)
        # An earlier run is looked for before the release gate is asked.
        self.assertLess(submit.index("SELECTrevisionFROMrunsWHEREworkflow_id=?1ANDidempotency_key=?2"),
                        submit.index("self.published_revision(app)?"))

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
