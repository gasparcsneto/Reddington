"""Phase 171: copies, hidden copies and a reply address on an e-mail; n8n's Send Email node converted.

The running check is `studio_phase171_email_copies_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


class Phase171Contract(unittest.TestCase):
    def test_the_node_and_the_editors_test_hold_the_three_lines(self):
        notify = read("src/workflow_notify.rs")
        for field in ("pub email_cc: Option<String>,", "pub email_bcc: Option<String>,", "pub email_reply_to: Option<String>,"):
            # Once on the node, once on the request of the editor's test.
            self.assertEqual(notify.count(field), 2, field)
        for field in ("email_cc", "email_bcc", "email_reply_to"):
            self.assertIn(f"{field}: self.{field}.clone(),", notify)
            self.assertIn(f'("{field}", self.{field}.as_deref()),', notify)
        # The same bound as the first line, and nothing that looks like a credential.
        check = notify[notify.index('("email_cc", self.email_cc.as_deref()),'):notify.index("validate_optional_profile_id(")]
        self.assertIn("!valid_text(line, crate::notify_email::MAX_TO_LINE, false)", check)
        self.assertIn("contains_secret_material(line)", check)

    def test_everyone_is_counted_together_after_the_lines_are_filled_in(self):
        notify = read("src/workflow_notify.rs")
        envelope = notify[notify.index("fn email_envelope("):notify.index("fn resolve_live_url(")]
        self.assertIn("crate::notify_email::addresses(&interpolate(line, vars, input)?, field)", envelope)
        self.assertLess(envelope.index("crate::notify_email::recipients("), envelope.index("crate::notify_email::everyone("))
        self.assertIn("crate::notify_email::reply_address(&interpolate(line, vars, input)?)?", envelope)
        # Refused before the server's variable is read: a message that names too many reaches nobody.
        self.assertLess(envelope.index("crate::notify_email::everyone("), envelope.index("let url_env = if live {"))
        mail = read("src/notify_email.rs")
        everyone = mail[mail.index("pub fn everyone("):mail.index("pub fn reply_address(")]
        self.assertIn("if to.len() + cc.len() + bcc.len() > MAX_RECIPIENTS {", everyone)
        self.assertIn(".filter(|address| !named(&to, address) && !named(&cc, address))", everyone)
        # What was written is never repeated in a refusal.
        addresses = mail[mail.index("pub fn addresses("):mail.index("pub fn recipients(")]
        self.assertIn('"{field} holds something that is not a plain address (name@domain)"', addresses)
        self.assertNotIn("{address}", addresses)

    def test_a_message_without_copies_keeps_its_id(self):
        mail = read("src/notify_email.rs")
        identity = mail[mail.index("pub fn message_id("):mail.index("pub async fn send(")]
        self.assertIn("if !envelope.cc.is_empty() || !envelope.bcc.is_empty() || envelope.reply_to.is_some() {", identity)
        # The id a message had before this phase, computed apart from the code under test.
        self.assertIn('"<reddington.42.mail.c2542d27f992ce34@example.com>"', read("src/notify_receipts.rs"))

    def test_the_helper_names_a_hidden_copy_only_to_the_server(self):
        helper = read("integrations/smtp_send.py")
        message = helper[helper.index("def message_of("):helper.index("def everyone(")]
        self.assertIn('message["Cc"] = ", ".join(request["cc"])', message)
        self.assertIn('message["Reply-To"] = request["reply_to"]', message)
        self.assertNotIn("bcc", message.replace("# Who else is named in the message. `bcc` is not", ""))
        self.assertNotIn("Bcc", message)
        everyone = helper[helper.index("def everyone("):helper.index("def expect(")]
        self.assertIn('for name in ("to", "cc", "bcc"):', everyone)
        send = helper[helper.index("def send("):helper.index("def main(")]
        # Read before a connection is opened; every address is asked for, and one refusal ends it.
        self.assertLess(send.index("addresses = everyone(request)"), send.index("smtplib.SMTP_SSL("))
        self.assertIn('for address in addresses:\n            # One refused address and nobody gets the message', send)
        mail = read("src/notify_email.rs")
        for line in ('request["cc"] = json!(envelope.cc);', 'request["bcc"] = json!(envelope.bcc);',
                     'request["reply_to"] = json!(address);'):
            self.assertIn(line, mail)

    def test_the_editor_has_the_fields_and_drops_empty_lines(self):
        page = read("web/index.html")
        fields = page[page.index('<div id="notify-email-fields" hidden>'):page.index('<label for="notify-credential-profile">')]
        for marker in ('id="notify-email-cc"', 'id="notify-email-bcc"', 'id="notify-email-reply-to"'):
            self.assertEqual(fields.count(marker), 1, marker)
        script = read("web/notify-studio.js")
        self.assertIn("[['notify-email-cc', 'email_cc'], ['notify-email-bcc', 'email_bcc'], ['notify-email-reply-to', 'email_reply_to']]", script)
        self.assertIn("if (line) next[field] = line", script)
        for field in ("email_cc", "email_bcc", "email_reply_to"):
            self.assertIn(f"binding.{field} ?? ''", script)
        self.assertIn("'notify-email-cc', 'notify-email-bcc', 'notify-email-reply-to', 'notify-smtp-env'", read("web/editor.js"))
        picker = read("web/expression-picker.js")
        for field in ("'notify-email-cc',", "'notify-email-bcc',", "'notify-email-reply-to',"):
            self.assertIn(field, picker)
        # Nothing new in the header.
        self.assertNotIn("notify-email", page[page.index("<header"):page.index("</header>")])

    def test_the_converter_names_the_server_and_never_sends(self):
        convert = read("src/n8n_convert.rs")
        self.assertIn('"emailSend" => send_email(id, parameters, &mut notes),', convert)
        self.assertIn('const SMTP_URL_ENV: &str = "N8N_SMTP_URL";', convert)
        body = convert[convert.index("fn send_email("):convert.index("fn respond(")]
        self.assertIn('"channel": "email", "severity": "info", "dry_run": true, "smtp_url_env": SMTP_URL_ENV,', " ".join(body.split()))
        self.assertIn('text(parameters, "operation") == Some("sendAndWait")', body)
        self.assertNotIn("credentials", body)
        self.assertIn("if fits(&node) {", body)

    def test_the_smoke_runs_in_ci_and_the_documents_say_what_changed(self):
        self.assertIn("python3 tests/studio_phase171_email_copies_smoke.py\n", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 171)", read("CHANGELOG.md"))
        self.assertIn("and no `bcc`", read("CHANGELOG.md"))
        self.assertIn("is\n  not in the step's output", read("docs/RELEASE_READINESS.md"))
        self.assertIn("## Phase 171: copies and a reply address on an e-mail; n8n's Send Email node", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of copies on an e-mail and of the converted Send Email node (Phase 171)", read("docs/RELEASE_READINESS.md"))
        [row] = [line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Send Email node |")]
        # Still not all of the node: no HTML, no attachments.
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 171: Cc, Bcc and Reply-To", row)
        self.assertNotIn("the converter does not map n8n's node yet", row)

    def test_a_hidden_copy_is_not_in_what_the_node_hands_on(self):
        notify = read("src/workflow_notify.rs")
        handed = notify[notify.index("fn handed_on(prepared: &PreparedNotify) -> Value {"):notify.index("pub fn prepare_notify(")]
        self.assertIn('shown.remove("bcc");', handed)
        # The output is built from that, and from nothing else of the payload.
        settle = notify[notify.index("pub fn settle_notify("):notify.index("pub fn execute_notify_claim(")]
        self.assertIn('output.insert("payload".into(), handed_on(prepared));', settle)
        self.assertNotIn("prepared.payload", settle)
        # The record of the delivery keeps the whole of it.
        record = notify[notify.index("fn insert_notification("):notify.index("pub fn settle_notify(")]
        self.assertIn("serde_json::to_string(&prepared.payload)", record)
        smoke = read("tests/studio_phase171_email_copies_smoke.py")
        for path in ('f"/api/run/{slug}"', '"/v1/chat/completions"', '"/v1/responses"', '"/api/webhooks/p171-hook"', '"subworkflow"'):
            self.assertIn(path, smoke)
        self.assertIn('check(holding == WRITTEN | {"notifications"}, holding)', smoke)


if __name__ == "__main__":
    unittest.main()
