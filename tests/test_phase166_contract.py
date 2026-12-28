"""Phase 166: a webhook whose callers sign the time with the body.

The running check is `studio_phase166_signed_time_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase166ContractTests(unittest.TestCase):
    def test_the_time_is_plain_seconds_within_the_window_and_part_of_what_is_signed(self):
        options = squash(read("src/webhook_options.rs"))
        self.assertIn("pubconstSIGNED_TIME_TOLERANCE_S:i64=300;", options)
        check = options[options.index("pubfntimed_signature_matches("):options.index("fnunhex(")]
        self.assertIn("iftime.is_empty()||time.len()>12||!time.bytes().all(|byte|byte.is_ascii_digit()){returnfalse;}", check)
        self.assertIn("if(now_s-seconds).abs()>SIGNED_TIME_TOLERANCE_S{returnfalse;}", check)
        # The text signed is built from the time as it was sent, in the form's own layout.
        self.assertIn('SignedTime::Stripe=>format!("{time}.").into_bytes(),', check)
        self.assertIn('SignedTime::Slack=>format!("v0:{time}:").into_bytes(),', check)
        self.assertIn("signed.extend_from_slice(body);letexpected=crate::channel_gateways::hmac_sha256(key,&signed);", check)
        # Compared in constant time, every signature offered, and never with an empty key.
        self.assertIn("ifkey.is_empty()||sent.is_empty()", check)
        self.assertIn("bool::from(expected.as_slice().ct_eq(&sent))", check)
        self.assertIn("found|matches", check)
        self.assertIn("ifoffered.is_empty()||offered.len()>MAX_SIGNATURES_OFFERED{returnfalse;}", check)
        # A second time in one header is refused.
        self.assertIn('Some(("t",_))iftime.is_some()=>returnfalse,', check)

    def test_the_form_is_the_triggers_and_is_refused_where_it_does_not_belong(self):
        options = squash(read("src/webhook_options.rs"))
        self.assertIn('"signature_timegoeswithauth:signature"', options)
        self.assertIn('"signature_timenamesitsownheaders:leavesignature_headerout"', options)
        triggers = squash(read("src/studio_triggers.rs"))
        gate = triggers[triggers.index("pubfnauthorize_webhook("):triggers.index("fnpreview_payload(")]
        self.assertIn("matchoptions.signature_time{None=>crate::webhook_options::signature_matches(expected.as_bytes(),sent,body),Some(form)=>crate::webhook_options::timed_signature_matches(form,expected.as_bytes(),sent,signed_time,body,now_ms.div_euclid(1_000),),}", gate)
        api = squash(read("src/studio_triggers_api.rs"))
        self.assertIn("signed_time:headers.get(reddington::webhook_options::SLACK_TIME_HEADER).and_then(|value|value.to_str().ok()),", api)
        # Before the body is read nothing signed can be checked.
        self.assertIn("signed:None,signed_time:None,", api)

    def test_the_studio_offers_both_forms_inside_the_trigger_editor(self):
        page = read("web/index.html")
        self.assertIn('<option value="stripe">The time and the body, as Stripe does</option>', page)
        self.assertIn('<option value="slack">The time and the body, as Slack does</option>', page)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("trigger-signature-time", header)
        editor = read("web/editor.js")
        self.assertIn("if (auth === 'signature' && signatureTime) options.signature_time = signatureTime", editor)
        runtime = read("web/trigger-runtime.js")
        self.assertIn("Stripe-Signature: t=$T,v1=$SIG", runtime)
        self.assertIn("X-Slack-Request-Timestamp: $T", runtime)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase166_signed_time_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A webhook whose callers sign the time with the body (Phase 166)", read("CHANGELOG.md"))
        self.assertIn("## Phase 166: a webhook whose callers sign the time with the body", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a webhook whose callers sign the time with the body (Phase 166)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 166: a time signed with the body", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
