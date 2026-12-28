//! The `email` channel of a notify node: one plain-text message handed to an SMTP server,
//! to up to ten addresses in all (`To`, `Cc` and those nobody else sees, `Bcc`).
//!
//! The server, and the account on it, come from one environment variable that
//! holds a URL (`smtps://user:password@host` or `smtp://user:password@host:587`).
//! Only that variable's name is stored; the helper process reads its value.
use crate::model::{Error, Result};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

/// How many addresses one message may go to, counting `To`, `Cc` and `Bcc` together.
pub const MAX_RECIPIENTS: usize = 10;
/// The longest address a mail server takes.
pub const MAX_ADDRESS: usize = 254;
/// The longest `email_to` line, which may hold `{{...}}`.
pub const MAX_TO_LINE: usize = 512;
const MAX_SUBJECT: usize = 255;
const TIMEOUT_MS: u64 = 20_000;
const MAX_REPLY_BYTES: usize = 4_096;

/// Who a message is from and to, and the variable that names the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    /// Named only when the message is to be sent and not just shown.
    pub url_env: Option<String>,
    pub from: String,
    pub to: Vec<String>,
    /// Named in the message, as `To` is.
    pub cc: Vec<String>,
    /// Given to the server and written nowhere in the message.
    pub bcc: Vec<String>,
    /// Where an answer goes, when not to the sender.
    pub reply_to: Option<String>,
    pub subject: String,
}

/// `name@domain` and nothing else: no display name, no quoting, ASCII only.
pub fn valid_address(value: &str) -> bool {
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    value.len() <= MAX_ADDRESS
        && !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&byte))
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// The addresses of one line (`email_to`, `email_cc`, `email_bcc`) after its
/// `{{...}}` were filled in. A line may name none.
pub fn addresses(line: &str, field: &str) -> Result<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for part in line.split([',', ';']) {
        let address = part.trim();
        if address.is_empty() {
            continue;
        }
        if !valid_address(address) {
            // The text may come from a run's input: it is not repeated here.
            return Err(Error::Invalid(format!(
                "{field} holds something that is not a plain address (name@domain)"
            )));
        }
        if !found
            .iter()
            .any(|known| known.eq_ignore_ascii_case(address))
        {
            found.push(address.to_owned());
        }
    }
    if found.len() > MAX_RECIPIENTS {
        return Err(Error::Invalid(format!(
            "{field} names more than {MAX_RECIPIENTS} addresses"
        )));
    }
    Ok(found)
}

/// The addresses of an `email_to` line after its `{{...}}` were filled in.
pub fn recipients(line: &str) -> Result<Vec<String>> {
    let found = addresses(line, "email_to")?;
    if found.is_empty() {
        return Err(Error::Invalid("email_to names no address".into()));
    }
    Ok(found)
}

/// `To`, `Cc` and `Bcc` as they are sent: an address gets one copy, under the
/// first of the three it is named in (so one named in `To` and in `Bcc` is
/// not hidden), and all three together name ten at most.
pub fn everyone(
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
) -> Result<(Vec<String>, Vec<String>, Vec<String>)> {
    let named = |known: &[String], address: &str| {
        known
            .iter()
            .any(|other| other.eq_ignore_ascii_case(address))
    };
    let cc: Vec<String> = cc
        .into_iter()
        .filter(|address| !named(&to, address))
        .collect();
    let bcc: Vec<String> = bcc
        .into_iter()
        .filter(|address| !named(&to, address) && !named(&cc, address))
        .collect();
    if to.len() + cc.len() + bcc.len() > MAX_RECIPIENTS {
        return Err(Error::Invalid(format!(
            "email_to, email_cc and email_bcc together name more than {MAX_RECIPIENTS} addresses"
        )));
    }
    Ok((to, cc, bcc))
}

/// The one address of an `email_reply_to` line after its `{{...}}` were
/// filled in, or none when the line came out empty.
pub fn reply_address(line: &str) -> Result<Option<String>> {
    let address = line.trim();
    if address.is_empty() {
        return Ok(None);
    }
    if !valid_address(address) {
        return Err(Error::Invalid(
            "email_reply_to is not one plain address (name@domain)".into(),
        ));
    }
    Ok(Some(address.to_owned()))
}

/// A subject is one line: what a run's input put into the title cannot start a header.
pub fn subject(title: &str) -> String {
    let line: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim().chars().take(MAX_SUBJECT).collect()
}

/// Whether the variable's value names a mail server at all. The helper reads the rest.
pub fn url_shape(value: &str) -> bool {
    let value = value.trim();
    value.starts_with("smtp://") || value.starts_with("smtps://")
}

fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/smtp_send.py")
}

/// Why a message was not sent, in words that hold nothing the server or the URL said.
fn reason(kind: &str, code: Option<u64>) -> String {
    let said = match kind {
        "bad_url" => {
            "the SMTP URL is not smtp://[user:password@]host[:port] or smtps://[user:password@]host[:port]"
        }
        "connect_failed" => "the mail server could not be reached",
        "timeout" => "the mail server did not answer in time",
        "tls_unavailable" => {
            "the mail server does not offer STARTTLS, so nothing was sent; use smtps:// or, for a relay that takes plain connections, end the URL with ?tls=none"
        }
        "tls_failed" => "the mail server's certificate was not accepted",
        "auth_unavailable" => "the mail server takes no sign-in on this connection",
        "auth_failed" => "the mail server refused the sign-in",
        "sender_refused" => "the mail server refused the sender",
        "recipient_refused" => "the mail server refused a recipient, so nothing was sent",
        "rejected" => "the mail server refused the message",
        "delivery_unknown" => UNKNOWN,
        _ => "the message could not be handed to the mail server",
    };
    match code {
        Some(code) => format!("notify email: {said} (SMTP {code})"),
        None => format!("notify email: {said}"),
    }
}

const UNKNOWN: &str = "the message was written to the mail server and no verdict came back: it may have been delivered and is not sent again";

/// What became of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The server took it: its reply code (250).
    Sent(u16),
    /// Nothing was delivered, and why. Sending again is a new try.
    Refused(String),
    /// The message was on its way and no verdict came back. It may have
    /// been delivered: nothing sends it again on its own.
    Unknown(String),
}

/// The id every attempt of one step gives its message: the run, the step,
/// and a digest of who it is to and what it says. A mail server or a reader
/// that sees it twice can tell a second copy from a new message, and a
/// person looking for a message in a mail server's log has what to look for.
pub fn message_id(run_id: i64, node_id: &str, envelope: &Envelope, text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for part in [
        envelope.from.as_str(),
        &envelope.to.join(","),
        &envelope.subject,
        text,
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    // A message with none of these keeps the id it had before they existed:
    // a step that was under way across an upgrade still names its message.
    if !envelope.cc.is_empty() || !envelope.bcc.is_empty() || envelope.reply_to.is_some() {
        for part in [
            envelope.cc.join(","),
            envelope.bcc.join(","),
            envelope.reply_to.clone().unwrap_or_default(),
        ] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
    }
    let digest = digest.finalize();
    let short: String = digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let step: String = node_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    let domain = envelope
        .from
        .rsplit_once('@')
        .map_or("localhost", |(_, domain)| domain);
    format!("<reddington.{run_id}.{step}.{short}@{domain}>")
}

/// Hands the message to the server. `Ok` holds the server's reply code (250).
/// A delivery that is not known to have happened is an error here too, with
/// its own words: for a caller with nothing to send again (the editor's test).
pub async fn send(envelope: &Envelope, text: &str) -> std::result::Result<u16, String> {
    match deliver(envelope, text, None).await {
        Delivery::Sent(code) => Ok(code),
        Delivery::Refused(why) | Delivery::Unknown(why) => Err(why),
    }
}

/// Hands the message to the server and says what became of it.
pub async fn deliver(envelope: &Envelope, text: &str, message_id: Option<&str>) -> Delivery {
    let Some(url_env) = envelope.url_env.as_deref() else {
        return Delivery::Refused("notify email dispatch is missing its server".into());
    };
    let Some(url) = std::env::var_os(url_env) else {
        return Delivery::Refused(format!(
            "notify smtp_url_env {url_env} is not set in the environment"
        ));
    };
    let mut request = json!({
        "url_env": url_env,
        "from": envelope.from,
        "to": envelope.to,
        "subject": envelope.subject,
        "text": text,
        "timeout_ms": TIMEOUT_MS,
    });
    if !envelope.cc.is_empty() {
        request["cc"] = json!(envelope.cc);
    }
    if !envelope.bcc.is_empty() {
        request["bcc"] = json!(envelope.bcc);
    }
    if let Some(address) = envelope.reply_to.as_deref() {
        request["reply_to"] = json!(address);
    }
    if let Some(id) = message_id {
        request["message_id"] = json!(id);
    }
    // Until the helper has the request, nothing can have been sent.
    let not_sent = || Delivery::Refused(reason("", None));
    // Once it has, only its own answer says what happened: without one the
    // message may be with the mail server.
    let unknown = || Delivery::Unknown(reason("delivery_unknown", None));
    let Ok(encoded) = serde_json::to_vec(&request) else {
        return not_sent();
    };
    let mut command = Command::new("/usr/bin/python3");
    command
        .args(["-I", "-u"])
        .arg(helper_path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env(url_env, url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // An operator's own certificate authority (a mail server inside the company).
    for name in ["SSL_CERT_FILE", "SSL_CERT_DIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let Ok(mut child) = command.spawn() else {
        return not_sent();
    };
    let Some(mut stdin) = child.stdin.take() else {
        return not_sent();
    };
    if stdin.write_all(&encoded).await.is_err() {
        // The helper reads all of its request before it does anything: a
        // request that did not reach it whole is one it cannot read.
        return not_sent();
    }
    drop(stdin);
    let Some(mut stdout) = child.stdout.take() else {
        return unknown();
    };
    let mut output = Vec::new();
    // The helper's own limit is per step of the conversation; this one is for all of it.
    let wait = Duration::from_millis(TIMEOUT_MS.saturating_mul(2));
    let answered = timeout(wait, async {
        (&mut stdout)
            .take(MAX_REPLY_BYTES as u64)
            .read_to_end(&mut output)
            .await
            .ok()?;
        child.wait().await.ok()
    })
    .await;
    // No answer in time, or a helper that ended without one: where in the
    // conversation it was is not known.
    if !matches!(answered, Ok(Some(_))) {
        return unknown();
    }
    let Ok(reply) = serde_json::from_slice::<Value>(&output) else {
        return unknown();
    };
    if reply.get("ok_helper") != Some(&Value::Bool(true)) {
        return unknown();
    }
    if let Some(kind) = reply.get("error").and_then(Value::as_str) {
        let why = reason(kind, reply.get("smtp_code").and_then(Value::as_u64));
        return if kind == "delivery_unknown" {
            Delivery::Unknown(why)
        } else {
            Delivery::Refused(why)
        };
    }
    match reply.get("status").and_then(Value::as_u64) {
        Some(code @ 200..=299) => Delivery::Sent(code as u16),
        _ => unknown(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_name_at_a_domain() {
        for good in [
            "ops@example.com",
            "first.last+tag@mail.example.co",
            "relay@localhost",
            "o'neil_x@ex-ample.org",
        ] {
            assert!(valid_address(good), "{good}");
        }
        for bad in [
            "",
            "ops",
            "@example.com",
            "ops@",
            "ops@@example.com",
            "ops @example.com",
            "ops@exa mple.com",
            "Ops <ops@example.com>",
            ".ops@example.com",
            "ops.@example.com",
            "o..ps@example.com",
            "ops@-example.com",
            "ops@example..com",
            "ops@example.com\r\nBcc: other@example.com",
            "öps@example.com",
        ] {
            assert!(!valid_address(bad), "{bad:?}");
        }
        let long = format!("{}@example.com", "a".repeat(65));
        assert!(!valid_address(&long));
    }

    #[test]
    fn a_line_of_addresses_is_split_checked_and_bounded() {
        assert_eq!(
            recipients(" a@example.com, b@example.com ;A@example.com,, ").unwrap(),
            vec!["a@example.com".to_owned(), "b@example.com".to_owned()]
        );
        assert!(recipients(" , ; ").is_err());
        let refused = recipients("a@example.com, not an address").unwrap_err();
        // What was written is not repeated: it may be a run's input.
        assert!(!refused.to_string().contains("not an address"), "{refused}");
        let many = (0..=MAX_RECIPIENTS)
            .map(|n| format!("n{n}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(recipients(&many).is_err());
        let most = (0..MAX_RECIPIENTS)
            .map(|n| format!("n{n}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(recipients(&most).unwrap().len(), MAX_RECIPIENTS);
    }

    fn list(line: &str) -> Vec<String> {
        addresses(line, "email_cc").unwrap()
    }

    #[test]
    fn copies_are_checked_as_the_first_line_is_and_may_be_none() {
        assert!(list(" , ; ").is_empty());
        assert_eq!(list("a@example.com; A@EXAMPLE.com"), vec!["a@example.com"]);
        let refused = addresses("a@example.com, Boss <b@example.com>", "email_bcc").unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("email_bcc holds something that is not a plain address"),
            "{refused}"
        );
        assert!(!refused.to_string().contains("Boss"), "{refused}");
        let many = (0..=MAX_RECIPIENTS)
            .map(|n| format!("n{n}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(
            addresses(&many, "email_cc")
                .unwrap_err()
                .to_string()
                .contains("email_cc names more than 10")
        );
    }

    #[test]
    fn everyone_gets_one_copy_and_ten_at_most_get_one() {
        let (to, cc, bcc) = everyone(
            list("a@example.com, b@example.com"),
            list("B@example.com, c@example.com"),
            list("a@example.com, C@example.com, d@example.com"),
        )
        .unwrap();
        // Named in `To`, an address is not hidden; named in `Cc`, it is not sent a second, hidden copy.
        assert_eq!(to, list("a@example.com, b@example.com"));
        assert_eq!(cc, list("c@example.com"));
        assert_eq!(bcc, list("d@example.com"));
        let line = |from: usize, count: usize| {
            (from..from + count)
                .map(|n| format!("n{n}@example.com"))
                .collect::<Vec<_>>()
                .join(",")
        };
        assert!(everyone(list(&line(0, 4)), list(&line(4, 3)), list(&line(7, 3))).is_ok());
        let over = everyone(list(&line(0, 4)), list(&line(4, 3)), list(&line(7, 4))).unwrap_err();
        assert!(
            over.to_string().contains("together name more than 10"),
            "{over}"
        );
        // The same ten named three times are ten.
        assert!(everyone(list(&line(0, 10)), list(&line(0, 10)), list(&line(0, 10))).is_ok());
    }

    #[test]
    fn an_answer_goes_to_one_address_or_to_the_sender() {
        assert_eq!(reply_address("  ").unwrap(), None);
        assert_eq!(
            reply_address(" help@example.com ").unwrap().as_deref(),
            Some("help@example.com")
        );
        for bad in [
            "a@example.com, b@example.com",
            "Help <help@example.com>",
            "help@example.com\r\nBcc: x@example.com",
        ] {
            let refused = reply_address(bad).unwrap_err().to_string();
            assert!(
                refused.contains("email_reply_to is not one plain address")
                    && !refused.contains("Bcc"),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_subject_is_one_bounded_line() {
        assert_eq!(
            subject(" Alert\r\nBcc: other@example.com\t! "),
            "Alert  Bcc: other@example.com !"
        );
        assert_eq!(subject(&"x".repeat(900)).chars().count(), MAX_SUBJECT);
    }

    #[test]
    fn a_reason_says_what_happened_and_nothing_the_server_said() {
        assert!(reason("tls_unavailable", None).contains("nothing was sent"));
        assert!(reason("recipient_refused", Some(550)).ends_with("(SMTP 550)"));
        assert_eq!(
            reason("something the helper made up", None),
            "notify email: the message could not be handed to the mail server"
        );
        assert!(url_shape(" smtps://mail.example.com "));
        assert!(url_shape("smtp://relay:25?tls=none"));
        assert!(!url_shape("https://mail.example.com"));
    }
}
