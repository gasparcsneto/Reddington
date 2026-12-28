"""Phase 158: email from a notify node, and what keeps the account out of what is stored.

The running check is `studio_phase158_notify_email_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    """Without spaces and line breaks, so a reformatting does not change what is compared."""
    return "".join(text.split())


class Phase158ContractTests(unittest.TestCase):
    def test_the_channel_is_one_of_the_node(self):
        notify = read("src/workflow_notify.rs")
        self.assertIn('Self::Email => "email",', notify)
        self.assertIn('Self::Email => "EMAIL",', notify)
        for field in ("pub smtp_url_env: Option<String>,", "pub email_from: Option<String>,", "pub email_to: Option<String>,"):
            # In the binding and in the editor's test request.
            self.assertEqual(notify.count(field), 2, field)
        self.assertIn('validate_env_name(name, "smtp_url_env")?;', notify)
        self.assertIn("!crate::notify_email::valid_address(from)", notify)

    def test_only_the_variables_name_is_kept(self):
        notify = squash(read("src/workflow_notify.rs"))
        envelope = notify[notify.index("fnemail_envelope("):notify.index("fnresolve_live_url(")]
        # The value is looked at for its shape and dropped; the envelope carries the name.
        self.assertIn("if!crate::notify_email::url_shape(&url){", envelope)
        self.assertIn("Some(name.to_owned())", envelope)
        self.assertNotIn("url_env:Some(url", envelope)
        send = squash(read("src/notify_email.rs"))
        # The helper is given the variable, not the request: the URL is not in what Rust writes to it.
        self.assertIn('"url_env":url_env,', send)
        self.assertIn(".env_clear()", send)
        self.assertIn(".env(url_env,url)", send)
        self.assertNotIn('"url":', send)

    def test_nothing_is_sent_without_tls_unless_the_url_says_so(self):
        helper = read("integrations/smtp_send.py")
        self.assertIn('if (name, value) != ("tls", "none") or url.scheme != "smtp" or plain:', helper)
        starttls = helper[helper.index('if server["mode"] == "starttls":'):helper.index('if server["user"] is not None:')]
        self.assertIn('raise Refused("tls_unavailable")', starttls)
        # The sign-in and the message come after it.
        self.assertLess(helper.index('link.starttls(context=context)'), helper.index("link.login("))
        self.assertLess(helper.index("link.login("), helper.index('link.mail(request["from"])'))
        self.assertIn("context = ssl.create_default_context()", helper)
        self.assertNotIn("CERT_NONE", helper)
        self.assertNotIn("check_hostname = False", helper)

    def test_one_refused_address_and_nothing_is_sent(self):
        helper = read("integrations/smtp_send.py")
        self.assertLess(helper.index('expect(link.rcpt(address), (250, 251), "recipient_refused")'),
                        helper.index("        hand_over(link, body)"))

    def test_a_message_that_was_written_is_never_called_refused_without_a_verdict(self):
        helper = read("integrations/smtp_send.py")
        hand_over = helper[helper.index("def hand_over(link, body):"):helper.index("def send(request):")]
        # Asking to send is refused or not; from the text on, no answer is "not known".
        self.assertLess(hand_over.index('expect(link.docmd("DATA"), (354,), "rejected")'), hand_over.index("link.send("))
        written = hand_over[hand_over.index("    try:"):hand_over.index("    # A verdict is a verdict")]
        self.assertIn("link.send(text + b\".\\r\\n\")", written)
        self.assertIn("reply = link.getreply()", written)
        self.assertIn("except (smtplib.SMTPException, OSError):", written)
        self.assertIn('raise Refused("delivery_unknown") from None', written)
        self.assertNotIn('"rejected"', written)
        send = squash(read("src/notify_email.rs"))
        # Once the helper has the request, only its own answer makes a refusal.
        after = send[send.index("drop(stdin);"):send.index("#[cfg(test)]")]
        self.assertNotIn("not_sent()", after)
        self.assertIn('ifkind=="delivery_unknown"{Delivery::Unknown(why)}else{Delivery::Refused(why)}', after)
        self.assertIn("Some(code@200..=299)=>Delivery::Sent(codeasu16),_=>unknown(),", after)

    def test_a_step_reads_its_receipt_before_it_sends(self):
        main = squash(read("src/main.rs"))
        step = main[main.index("asyncfnsettle_email_step("):main.index("asyncfnrepair_schema_reply(")]
        self.assertLess(step.index("s.begin_email_delivery("), step.index("deliver(&envelope,&prepared.message,Some(&id))"))
        self.assertIn("Before::Send=>Some(deliver(&envelope,&prepared.message,Some(&id)).await),"
                      "Before::SentEarlier|Before::Unconfirmed(_)=>None,", step)
        # How the attempt ended is written before the step is settled, and an
        # uncertain one stops the step: no retry of the node sends it again.
        for outcome, then in (("Sent", "s.finish_sent_notify("), ("Refused", "s.fail_notify_claim("),
                              ("Unknown", "s.stop_notify_claim(")):
            self.assertIn(f"s.settle_email_delivery(&claim,Outcome::{outcome},now)?;{then}", step)
        self.assertIn("(Before::Unconfirmed(earlier),_)=>s.stop_notify_claim(", step)
        notify = squash(read("src/workflow_notify.rs"))
        stop = notify[notify.index("pubfnstop_notify_claim("):notify.index("pubfnsettle_notify_test(")]
        self.assertIn("self.fail_with_reason(claim,Failure::Stopped,&error,now)", stop)
        # Every live email step goes this way; the editor's test has nothing to send again.
        self.assertIn("Ok(Ok(prepared))ifprepared.email.is_some()=>{ifsettle_email_step(&store,claim,prepared).await.is_err()", main)

    def test_the_receipt_is_fenced_and_kept_in_sqlite(self):
        receipts = read("src/notify_receipts.rs")
        self.assertIn("CREATE TABLE IF NOT EXISTS notify_email_receipts (", receipts)
        self.assertIn("state TEXT NOT NULL CHECK(state IN ('started','sent','refused','unknown')),", receipts)
        self.assertIn("PRIMARY KEY (run_id, node_id)", receipts)
        begin = squash(receipts[receipts.index("pub fn begin_email_delivery("):receipts.index("pub fn settle_email_delivery(")])
        # The workspace is read, and the lease checked, before anything is written.
        self.assertLess(begin.index("self.workspace_for_workflow(workflow_id)?;"), begin.index("crate::sqlite::valid_lease(&tx,claim,now)?;"))
        self.assertLess(begin.index("crate::sqlite::valid_lease(&tx,claim,now)?;"), begin.index("INSERTINTOnotify_email_receipts"))
        settle = receipts[receipts.index("pub fn settle_email_delivery("):receipts.index("pub fn email_receipt(")]
        self.assertIn("WHERE run_id=?1 AND node_id=?2 AND attempt=?3 AND {open}", settle)
        self.assertIn("crate::notify_receipts::migrate(&tx)?;", read("src/sqlite.rs"))
        self.assertIn("s.tend_email_receipts(now_ms())", read("src/token_streams.rs"))
        self.assertIn('protection["email_deliveries"] = serde_json::json!({', read("src/studio_system.rs"))
        # The version of the database does not change.
        self.assertNotIn("user_version", receipts)

    def test_the_message_id_is_the_steps_and_cannot_end_a_header(self):
        helper = read("integrations/smtp_send.py")
        self.assertIn("if given is not None and (not isinstance(given, str) or not MESSAGE_ID.fullmatch(given)):", helper)
        self.assertIn('message["Message-ID"] = given or make_msgid(', helper)
        send = squash(read("src/notify_email.rs"))
        self.assertIn('format!("<reddington.{run_id}.{step}.{short}@{domain}>")', send)
        self.assertIn(".filter(|c|c.is_ascii_alphanumeric()||matches!(c,'-'|'_'))", send)

    def test_what_the_server_said_is_not_repeated(self):
        helper = read("integrations/smtp_send.py")
        answer = helper[helper.index("def main():"):]
        self.assertIn('answer = {"ok_helper": True, "error": refused.kind}', answer)
        self.assertNotIn("str(", answer)
        send = read("src/notify_email.rs")
        self.assertIn('_ => "the message could not be handed to the mail server",', send)
        self.assertIn(".stderr(Stdio::null())", send)

    def test_an_older_table_is_made_again_without_a_new_version(self):
        notify = read("src/workflow_notify.rs")
        self.assertIn("'telegram','webhook','email')", notify)
        migrate = notify[notify.index("pub(crate) fn migrate_email_channel("):notify.index("fn now_ms()")]
        self.assertIn("""made.is_none_or(|sql| sql.contains("'email'"))""", migrate)
        self.assertNotIn("user_version", migrate)
        self.assertIn("FROM notifications_before_email;", migrate)
        self.assertIn("crate::workflow_notify::migrate_email_channel(&tx)?;", read("src/sqlite.rs"))

    def test_the_editor_has_the_fields(self):
        page = read("web/index.html")
        for needle in ('<option value="email">Email (SMTP)</option>', 'id="notify-email-fields" hidden',
                       'id="notify-smtp-env"', 'id="notify-email-from"', 'id="notify-email-to"'):
            self.assertIn(needle, page)
        script = read("web/notify-studio.js")
        self.assertIn("if (email) email.hidden = channel !== 'email'", script)
        self.assertIn("if (next.channel === 'email') {", script)
        self.assertIn("'notify-email-to',", read("web/expression-picker.js"))
        self.assertIn("'notify-smtp-env', 'notify-email-from', 'notify-email-to']", read("web/editor.js"))

    def test_it_is_documented_and_run_by_ci(self):
        self.assertIn("python3 tests/studio_phase158_notify_email_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Email from a notify node (Phase 158)", read("CHANGELOG.md"))
        self.assertIn("## Phase 158: email from a notify node", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of email from a notify node (Phase 158)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("# SMTP_URL=", read(".env.example"))


if __name__ == "__main__":
    unittest.main()
