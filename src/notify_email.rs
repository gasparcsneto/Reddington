//! The `email` channel of a notify node: one plain-text message handed to an SMTP server.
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

/// How many addresses one message may go to.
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

/// The addresses of an `email_to` line after its `{{...}}` were filled in.
pub fn recipients(line: &str) -> Result<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for part in line.split([',', ';']) {
        let address = part.trim();
        if address.is_empty() {
            continue;
        }
        if !valid_address(address) {
            // The text may come from a run's input: it is not repeated here.
            return Err(Error::Invalid(
                "email_to holds something that is not a plain address (name@domain)".into(),
            ));
        }
        if !found
            .iter()
            .any(|known| known.eq_ignore_ascii_case(address))
        {
            found.push(address.to_owned());
        }
    }
    if found.is_empty() {
        return Err(Error::Invalid("email_to names no address".into()));
    }
    if found.len() > MAX_RECIPIENTS {
        return Err(Error::Invalid(format!(
            "email_to names more than {MAX_RECIPIENTS} addresses"
        )));
    }
    Ok(found)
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
        _ => "the message could not be handed to the mail server",
    };
    match code {
        Some(code) => format!("notify email: {said} (SMTP {code})"),
        None => format!("notify email: {said}"),
    }
}

/// Hands the message to the server. `Ok` holds the server's reply code (250).
pub async fn send(envelope: &Envelope, text: &str) -> std::result::Result<u16, String> {
    let Some(url_env) = envelope.url_env.as_deref() else {
        return Err("notify email dispatch is missing its server".into());
    };
    let Some(url) = std::env::var_os(url_env) else {
        return Err(format!(
            "notify smtp_url_env {url_env} is not set in the environment"
        ));
    };
    let request = json!({
        "url_env": url_env,
        "from": envelope.from,
        "to": envelope.to,
        "subject": envelope.subject,
        "text": text,
        "timeout_ms": TIMEOUT_MS,
    });
    let encoded = serde_json::to_vec(&request).map_err(|_| reason("", None))?;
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
    let mut child = command.spawn().map_err(|_| reason("", None))?;
    let mut stdin = child.stdin.take().ok_or_else(|| reason("", None))?;
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| reason("", None))?;
    drop(stdin);
    let mut stdout = child.stdout.take().ok_or_else(|| reason("", None))?;
    let mut output = Vec::new();
    // The helper's own limit is per step of the conversation; this one is for all of it.
    let wait = Duration::from_millis(TIMEOUT_MS.saturating_mul(2));
    timeout(wait, async {
        (&mut stdout)
            .take(MAX_REPLY_BYTES as u64)
            .read_to_end(&mut output)
            .await
            .map_err(|_| reason("", None))?;
        child.wait().await.map_err(|_| reason("", None))
    })
    .await
    .map_err(|_| reason("timeout", None))??;
    let reply: Value = serde_json::from_slice(&output).map_err(|_| reason("", None))?;
    if reply.get("ok_helper") != Some(&Value::Bool(true)) {
        return Err(reason("", None));
    }
    if let Some(kind) = reply.get("error").and_then(Value::as_str) {
        return Err(reason(kind, reply.get("smtp_code").and_then(Value::as_u64)));
    }
    match reply.get("status").and_then(Value::as_u64) {
        Some(code @ 200..=299) => Ok(code as u16),
        _ => Err(reason("", None)),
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
