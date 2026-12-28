"""Phase 164: a webhook whose callers sign the body.

The running check is `studio_phase164_webhook_signature_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase164ContractTests(unittest.TestCase):
    def test_the_signature_is_compared_in_constant_time_against_the_bodys_mac(self):
        options = squash(read("src/webhook_options.rs"))
        check = options[options.index("pubfnsignature_matches(key:&[u8],sent:Option<&str>,body:&[u8])->bool{"):options.index("fnunhex(")]
        self.assertIn("ifkey.is_empty()||sent.is_empty()||sent.len()>MAX_SIGNATURE_CHARS{returnfalse;}", check)
        self.assertIn("letexpected=crate::channel_gateways::hmac_sha256(key,body);", check)
        self.assertIn("bool::from(expected.as_slice().ct_eq(&sent))", check)
        # Compared as bytes: no text comparison of what the caller sent.
        self.assertNotIn("==expected", check)

    def test_the_header_cannot_be_one_that_carries_another_credential(self):
        options = squash(read("src/webhook_options.rs"))
        rule = options[options.index("fnvalid_signature_header(name:&str)->bool{"):options.index("pubfnsignature_matches(")]
        for name in ('"authorization"', '"cookie"', '"x-reddington-secret"', '"x-api-key"'):
            self.assertIn(name, rule)
        self.assertIn('"signature_headergoeswithauth:signature"', options)
        self.assertIn("ifself.auth==WebhookAuth::Signature&&self.files{", options)

    def test_no_signature_is_checked_before_the_body_is_read(self):
        triggers = squash(read("src/studio_triggers.rs"))
        self.assertIn("WebhookAuth::Signature=>signed.is_some_and(|(sent,body)|matchoptions.signature_time{None=>crate::webhook_options::signature_matches(expected.as_bytes(),sent,body),", triggers)
        api = squash(read("src/studio_triggers_api.rs"))
        early = api[api.index("fnwould_admit("):api.index("asyncfnread_body(")]
        self.assertIn("signed:None,", early)
        # The call itself is checked with the header and the body, and the header is not handed on.
        self.assertIn("signed:Some((headers.get(signature_header.as_str()).and_then(|value|value.to_str().ok()),&body,)),", api)
        self.assertIn("options.auth!=WebhookAuth::Signature||name.as_str()!=signature_header", api)

    def test_the_studio_offers_the_sign_in_and_its_header(self):
        page = read("web/index.html")
        self.assertIn('<option value="signature">Signature of the body (HMAC-SHA256 with the secret)</option>', page)
        self.assertIn('id="trigger-signature-header"', page)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("trigger-signature-header", header)
        editor = read("web/editor.js")
        self.assertIn("if (auth === 'signature' && signatureHeader) options.signature_header = signatureHeader", editor)
        self.assertIn("byId('trigger-signature-header-label').hidden = binding.options?.auth !== 'signature'", editor)
        runtime = read("web/trigger-runtime.js")
        self.assertIn("openssl dgst -sha256 -hmac", runtime)
        # The example never puts the secret in a header.
        signed = runtime[runtime.index("if (authEnv && auth === 'signature') {"):runtime.index("// How the caller signs in follows the trigger")]
        self.assertNotIn("X-Reddington-Secret", signed)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase164_webhook_signature_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A webhook whose callers sign the body (Phase 164)", read("CHANGELOG.md"))
        self.assertIn("## Phase 164: a webhook whose callers sign the body", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a webhook whose callers sign the body (Phase 164)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
