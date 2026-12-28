//! What a webhook trigger asks of its callers beyond a path and a method:
//! how they sign in, which addresses may call, which pages may call it from
//! a browser, and whether the body is handed on as it was sent.
//!
//! No option holds a credential. Basic, JWT and signature sign-in read
//! theirs from the environment variable the trigger already names in
//! `secret_env`.

use crate::model::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::net::IpAddr;
use subtle::ConstantTimeEq;

/// Workflow schema version from which a trigger may carry these options.
pub const IR_VERSION: u32 = 30;
const MAX_ADDRESSES: usize = 32;
const MAX_ORIGINS: usize = 16;
const MAX_ORIGIN_CHARS: usize = 200;
const MAX_TOKEN_BYTES: usize = 8_192;
/// How far ahead of this server's clock a token's "not before" may be.
const CLOCK_LEEWAY_S: i64 = 60;

/// The header a signed call carries its signature in unless the trigger
/// names another: the one GitHub and services that follow it send.
pub const DEFAULT_SIGNATURE_HEADER: &str = "x-hub-signature-256";
/// The headers of the two forms that sign the time with the body.
pub const STRIPE_SIGNATURE_HEADER: &str = "stripe-signature";
pub const SLACK_SIGNATURE_HEADER: &str = "x-slack-signature";
pub const SLACK_TIME_HEADER: &str = "x-slack-request-timestamp";
/// How far from this server's clock a signed time may be, either way: what
/// both services tell receivers to allow.
pub const SIGNED_TIME_TOLERANCE_S: i64 = 300;
/// How many signatures one header may offer (a secret being replaced is
/// signed with the old and the new).
const MAX_SIGNATURES_OFFERED: usize = 8;
const MAX_SIGNATURE_HEADER_CHARS: usize = 64;
const MAX_SIGNATURE_CHARS: usize = 200;

/// How a caller proves it may fire the webhook. All four read the value of
/// the trigger's `secret_env`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookAuth {
    /// The value itself, in `X-Reddington-Secret` or as a bearer token.
    #[default]
    Secret,
    /// `Authorization: Basic`, where the variable holds `user:password`.
    Basic,
    /// `Authorization: Bearer` with a token signed (HS256) with the value.
    Jwt,
    /// The body signed with the value (HMAC-SHA256), sent in a header as
    /// hex or base64, with or without `sha256=` before it. The value itself
    /// never travels.
    Signature,
}

impl WebhookAuth {
    fn is_default(&self) -> bool {
        *self == Self::Secret
    }
}

/// A form in which a caller signs the time of the call together with the
/// body, so that a call caught on its way is of no use once the time has
/// passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedTime {
    /// `Stripe-Signature: t=<seconds>,v1=<hex>`, signed over `<t>.<body>`.
    Stripe,
    /// `X-Slack-Signature: v0=<hex>` with `X-Slack-Request-Timestamp`,
    /// signed over `v0:<t>:<body>`.
    Slack,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookOptions {
    #[serde(default, skip_serializing_if = "WebhookAuth::is_default")]
    pub auth: WebhookAuth,
    /// With `auth: signature`, the header the signature comes in. Unset:
    /// `X-Hub-Signature-256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_header: Option<String>,
    /// With `auth: signature`, the form in which the caller signs the time
    /// with the body. Unset: the body alone is signed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_time: Option<SignedTime>,
    /// Addresses or networks (`203.0.113.7`, `10.0.0.0/8`, `2001:db8::/32`)
    /// the call may come from. Empty: any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_ips: Vec<String>,
    /// Pages that may call the webhook from a browser (`https://app.example`
    /// or `*`). Empty: none, as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_origins: Vec<String>,
    /// Hand the body on as the text that was sent, not parsed as JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raw_body: bool,
    /// Take files: a form with files, or a body that is one file. They are
    /// put into the File Vault of the workflow's workspace
    /// (`crate::webhook_files`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
}

impl WebhookOptions {
    pub fn validate(&self, has_secret: bool) -> Result<()> {
        if self.auth != WebhookAuth::Secret && !has_secret {
            return Err(Error::Invalid(
                "basic, jwt and signature webhook sign-in require secret_env".into(),
            ));
        }
        match (&self.signature_header, self.auth) {
            (None, _) => {}
            (Some(name), WebhookAuth::Signature) => {
                if !valid_signature_header(name) {
                    return Err(Error::Invalid(format!(
                        "signature_header is a header name of letters, digits and hyphens that carries no other credential, not {name:?}"
                    )));
                }
            }
            (Some(_), _) => {
                return Err(Error::Invalid(
                    "signature_header goes with auth: signature".into(),
                ));
            }
        }
        if self.signature_time.is_some() {
            if self.auth != WebhookAuth::Signature {
                return Err(Error::Invalid(
                    "signature_time goes with auth: signature".into(),
                ));
            }
            // Each form has its own headers; a trigger does not rename them.
            if self.signature_header.is_some() {
                return Err(Error::Invalid(
                    "signature_time names its own headers: leave signature_header out".into(),
                ));
            }
        }
        if self.auth == WebhookAuth::Signature && self.files {
            // A call that brings files has its body read only once the
            // caller is known, and a signature is known only from the body.
            return Err(Error::Invalid(
                "a webhook that takes files cannot sign callers in by a body signature".into(),
            ));
        }
        if self.files {
            // A file is stored, and a vault has room for so many: not from
            // whoever finds the address.
            if !has_secret && self.allowed_ips.is_empty() {
                return Err(Error::Invalid(
                    "a webhook that takes files needs secret_env or allowed_ips".into(),
                ));
            }
            if self.raw_body {
                return Err(Error::Invalid(
                    "a webhook hands its body on as text (raw_body) or takes files, not both"
                        .into(),
                ));
            }
        }
        if self.allowed_ips.len() > MAX_ADDRESSES {
            return Err(Error::Invalid(format!(
                "a webhook allows at most {MAX_ADDRESSES} addresses"
            )));
        }
        for entry in &self.allowed_ips {
            Network::parse(entry).ok_or_else(|| {
                Error::Invalid(format!(
                    "allowed_ips entries are addresses or networks such as 203.0.113.7 or 10.0.0.0/8, not {entry:?}"
                ))
            })?;
        }
        if self.allowed_origins.len() > MAX_ORIGINS {
            return Err(Error::Invalid(format!(
                "a webhook allows at most {MAX_ORIGINS} origins"
            )));
        }
        for origin in &self.allowed_origins {
            if !valid_origin(origin) {
                return Err(Error::Invalid(format!(
                    "allowed_origins entries are `*` or an origin such as https://app.example, not {origin:?}"
                )));
            }
        }
        Ok(())
    }

    /// The header a signed call's signature is read from, in lower case.
    pub fn signature_header(&self) -> String {
        self.signature_header
            .as_deref()
            .unwrap_or(match self.signature_time {
                None => DEFAULT_SIGNATURE_HEADER,
                Some(SignedTime::Stripe) => STRIPE_SIGNATURE_HEADER,
                Some(SignedTime::Slack) => SLACK_SIGNATURE_HEADER,
            })
            .to_ascii_lowercase()
    }

    /// Whether a call from this address is let in.
    pub fn allows_address(&self, peer: IpAddr) -> bool {
        self.allowed_ips.is_empty()
            || self
                .allowed_ips
                .iter()
                .filter_map(|entry| Network::parse(entry))
                .any(|network| network.contains(peer))
    }

    /// What to answer in `Access-Control-Allow-Origin` to a page at `origin`,
    /// if anything.
    pub fn allow_origin(&self, origin: Option<&str>) -> Option<String> {
        if self.allowed_origins.iter().any(|allowed| allowed == "*") {
            return Some("*".into());
        }
        let origin = origin?;
        self.allowed_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin))
            .then(|| origin.to_owned())
    }
}

/// `scheme://host[:port]`, with nothing after it.
fn valid_origin(origin: &str) -> bool {
    if origin == "*" {
        return true;
    }
    let Some(host) = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
    else {
        return false;
    };
    origin.len() <= MAX_ORIGIN_CHARS
        && !host.is_empty()
        && host.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
        })
}

/// An address, or every address that shares its first `prefix` bits.
struct Network {
    address: IpAddr,
    prefix: u32,
}

impl Network {
    fn parse(text: &str) -> Option<Self> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address = plain(address.parse().ok()?);
        let width = if address.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(prefix) if prefix.bytes().all(|byte| byte.is_ascii_digit()) => {
                prefix.parse().ok().filter(|bits| *bits <= width)?
            }
            Some(_) => return None,
            None => width,
        };
        Some(Self { address, prefix })
    }

    fn contains(&self, peer: IpAddr) -> bool {
        match (self.address, plain(peer)) {
            (IpAddr::V4(network), IpAddr::V4(peer)) => {
                let mask = u32::MAX.checked_shl(32 - self.prefix).unwrap_or_default();
                u32::from(network) & mask == u32::from(peer) & mask
            }
            (IpAddr::V6(network), IpAddr::V6(peer)) => {
                let mask = u128::MAX.checked_shl(128 - self.prefix).unwrap_or_default();
                u128::from(network) & mask == u128::from(peer) & mask
            }
            _ => false,
        }
    }
}

/// An IPv4 address written as IPv6 (`::ffff:192.0.2.1`) is that IPv4 address.
fn plain(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

/// A header that may carry a signature: a plain name, and not one of those
/// that carry a credential or are written by the connection itself.
fn valid_signature_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= MAX_SIGNATURE_HEADER_CHARS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !matches!(
            lower.as_str(),
            "authorization"
                | "proxy-authorization"
                | "cookie"
                | "x-reddington-secret"
                | "x-api-key"
                | "host"
                | "origin"
                | "content-type"
                | "content-length"
                | "user-agent"
        )
}

/// Whether `sent` is the HMAC-SHA256 of `body` under `key`: 64 hex digits
/// or base64, with or without `sha256=` before it.
pub fn signature_matches(key: &[u8], sent: Option<&str>, body: &[u8]) -> bool {
    let Some(sent) = sent.map(str::trim) else {
        return false;
    };
    if key.is_empty() || sent.is_empty() || sent.len() > MAX_SIGNATURE_CHARS {
        return false;
    }
    let sent = match sent.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("sha256=") => &sent[7..],
        _ => sent,
    };
    let Some(sent) = unhex(sent).or_else(|| crate::transform_codec::base64_any(sent)) else {
        return false;
    };
    let expected = crate::channel_gateways::hmac_sha256(key, body);
    bool::from(expected.as_slice().ct_eq(&sent))
}

/// Whether a call that signs its time is let in: the time is within
/// `SIGNED_TIME_TOLERANCE_S` of `now_s`, and a signature offered is the
/// HMAC-SHA256, under `key`, of the time and the body joined as the form
/// says. `sent` is the signature header and `time_header` the separate
/// header the Slack form carries the time in.
pub fn timed_signature_matches(
    form: SignedTime,
    key: &[u8],
    sent: Option<&str>,
    time_header: Option<&str>,
    body: &[u8],
    now_s: i64,
) -> bool {
    let Some(sent) = sent.map(str::trim) else {
        return false;
    };
    if key.is_empty() || sent.is_empty() || sent.len() > MAX_SIGNATURE_CHARS * 4 {
        return false;
    }
    // The time as it was written, and the signatures offered for it.
    let (time, offered): (&str, Vec<&str>) = match form {
        SignedTime::Stripe => {
            let mut time = None;
            let mut offered = Vec::new();
            for part in sent.split(',') {
                match part.trim().split_once('=') {
                    // A second time in one header is not a header this form writes.
                    Some(("t", _)) if time.is_some() => return false,
                    Some(("t", value)) => time = Some(value),
                    Some(("v1", value)) => offered.push(value),
                    // Other schemes (`v0`) are not this one.
                    _ => {}
                }
            }
            match time {
                Some(time) => (time, offered),
                None => return false,
            }
        }
        SignedTime::Slack => {
            let Some(time) = time_header.map(str::trim) else {
                return false;
            };
            match sent.strip_prefix("v0=") {
                Some(signature) => (time, vec![signature]),
                None => return false,
            }
        }
    };
    if offered.is_empty() || offered.len() > MAX_SIGNATURES_OFFERED {
        return false;
    }
    // Seconds, in digits only: no sign, no fraction, nothing a parser would guess at.
    if time.is_empty() || time.len() > 12 || !time.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(seconds) = time.parse::<i64>() else {
        return false;
    };
    if (now_s - seconds).abs() > SIGNED_TIME_TOLERANCE_S {
        return false;
    }
    let mut signed = match form {
        SignedTime::Stripe => format!("{time}.").into_bytes(),
        SignedTime::Slack => format!("v0:{time}:").into_bytes(),
    };
    signed.extend_from_slice(body);
    let expected = crate::channel_gateways::hmac_sha256(key, &signed);
    // Every signature offered is compared, whether or not an earlier one matched.
    offered.iter().fold(false, |found, signature| {
        let matches =
            unhex(signature).is_some_and(|sent| bool::from(expected.as_slice().ct_eq(&sent)));
        found | matches
    })
}

/// The bytes of exactly 64 hex digits.
fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..32)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok())
        .collect()
}

/// Whether `Authorization: Basic …` carries the `user:password` in `expected`.
pub fn basic_matches(expected: &str, authorization: Option<&str>) -> bool {
    if !expected.contains(':') {
        return false;
    }
    let Some(encoded) = authorization.map(str::trim).and_then(|value| {
        value
            .strip_prefix("Basic ")
            .or_else(|| value.strip_prefix("basic "))
    }) else {
        return false;
    };
    crate::transform_codec::base64_any(encoded)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|sent| crate::published_apps::tokens_match(expected, &sent))
}

/// The claims of a token signed with `key` (HS256) and in date at `now_s`.
/// A token that names another algorithm, `none` included, is refused.
pub fn jwt_claims(key: &[u8], token: &str, now_s: i64) -> Option<Map<String, Value>> {
    if key.is_empty() || token.len() > MAX_TOKEN_BYTES {
        return None;
    }
    let mut parts = token.split('.');
    let (header, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let decode = crate::transform_codec::base64_any;
    let header: Value = serde_json::from_slice(&decode(header)?).ok()?;
    if header.get("alg").and_then(Value::as_str) != Some("HS256") {
        return None;
    }
    let signed = &token[..header_and_payload_len(token)?];
    let expected = crate::channel_gateways::hmac_sha256(key, signed.as_bytes());
    let sent = decode(signature)?;
    if !bool::from(expected.as_slice().ct_eq(&sent)) {
        return None;
    }
    let claims: Map<String, Value> = serde_json::from_slice(&decode(payload)?).ok()?;
    let time = |name: &str| match claims.get(name) {
        None => Some(None),
        Some(value) => value
            .as_i64()
            .or_else(|| value.as_f64().map(|at| at as i64))
            .map(Some),
    };
    if time("exp")?.is_some_and(|until| until <= now_s)
        || time("nbf")?.is_some_and(|from| from > now_s + CLOCK_LEEWAY_S)
    {
        return None;
    }
    Some(claims)
}

/// Where the signature's dot is: the signed text is everything before it.
fn header_and_payload_len(token: &str) -> Option<usize> {
    token.rfind('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel_gateways::hmac_sha256;

    fn options(ips: &[&str], origins: &[&str]) -> WebhookOptions {
        WebhookOptions {
            allowed_ips: ips.iter().map(|item| (*item).to_owned()).collect(),
            allowed_origins: origins.iter().map(|item| (*item).to_owned()).collect(),
            ..Default::default()
        }
    }

    fn b64(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut text = String::new();
        for chunk in bytes.chunks(3) {
            let group = u32::from(chunk[0]) << 16
                | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
                | u32::from(*chunk.get(2).unwrap_or(&0));
            for index in 0..=chunk.len() {
                text.push(ALPHABET[(group >> (18 - 6 * index) & 63) as usize] as char);
            }
        }
        text
    }

    fn token(key: &[u8], header: &str, claims: &str) -> String {
        let signed = format!("{}.{}", b64(header.as_bytes()), b64(claims.as_bytes()));
        let signature = hmac_sha256(key, signed.as_bytes());
        format!("{signed}.{}", b64(&signature))
    }

    #[test]
    fn addresses_and_networks_are_matched_bit_by_bit() {
        let rule = options(
            &["203.0.113.7", "10.0.0.0/8", "2001:db8::/32", "0.0.0.0/0"],
            &[],
        );
        rule.validate(false).unwrap();
        let only = options(&["203.0.113.7", "10.0.0.0/8", "2001:db8::/32"], &[]);
        let allows = |text: &str| only.allows_address(text.parse().unwrap());
        assert!(allows("203.0.113.7") && allows("10.255.0.1") && allows("2001:db8:1::5"));
        assert!(!allows("203.0.113.8") && !allows("11.0.0.1") && !allows("2001:db9::1"));
        // An IPv4 caller seen through an IPv6 socket is still that IPv4 caller.
        assert!(allows("::ffff:10.1.2.3") && !allows("::ffff:192.0.2.1"));
        // No list: anyone, as before.
        assert!(options(&[], &[]).allows_address("192.0.2.1".parse().unwrap()));
        for bad in [
            "10.0.0.0/33",
            "10.0.0/8",
            "example.com",
            "10.0.0.1/",
            "::/129",
            "1.2.3.4/-1",
        ] {
            assert!(options(&[bad], &[]).validate(false).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_listed_origins_are_answered() {
        let rule = options(&[], &["https://app.example", "http://localhost:5173"]);
        rule.validate(false).unwrap();
        assert_eq!(
            rule.allow_origin(Some("https://APP.example")).as_deref(),
            Some("https://APP.example")
        );
        assert_eq!(rule.allow_origin(Some("https://evil.example")), None);
        assert_eq!(rule.allow_origin(None), None);
        assert_eq!(
            options(&[], &["*"]).allow_origin(None).as_deref(),
            Some("*")
        );
        assert_eq!(
            options(&[], &[]).allow_origin(Some("https://app.example")),
            None
        );
        for bad in [
            "app.example",
            "https://app.example/",
            "https://app.example/path",
            "https://",
            "null",
            "https://a b",
        ] {
            assert!(options(&[], &[bad]).validate(false).is_err(), "{bad}");
        }
    }

    #[test]
    fn taking_files_needs_a_caller_who_is_known() {
        let files = |ips: &[&str], raw_body| WebhookOptions {
            files: true,
            raw_body,
            ..options(ips, &[])
        };
        assert!(
            files(&[], false)
                .validate(false)
                .unwrap_err()
                .to_string()
                .contains("secret_env or allowed_ips")
        );
        files(&[], false).validate(true).unwrap();
        files(&["10.0.0.0/8"], false).validate(false).unwrap();
        assert!(
            files(&[], true)
                .validate(true)
                .unwrap_err()
                .to_string()
                .contains("not both")
        );
        // Written only when set, so a webhook saved before reads as it was.
        assert_eq!(
            serde_json::to_value(files(&[], false)).unwrap(),
            serde_json::json!({"files": true})
        );
        assert_eq!(
            serde_json::to_value(WebhookOptions::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn sign_in_other_than_the_secret_needs_the_variable() {
        let basic = WebhookOptions {
            auth: WebhookAuth::Basic,
            ..Default::default()
        };
        assert!(basic.validate(false).is_err());
        basic.validate(true).unwrap();
        // Options left at their defaults are not written out.
        assert_eq!(
            serde_json::to_string(&WebhookOptions::default()).unwrap(),
            "{}"
        );
    }

    #[test]
    fn basic_sign_in_compares_the_whole_pair() {
        let header = format!("Basic {}", b64(b"hook:s3cret-pass"));
        assert!(basic_matches("hook:s3cret-pass", Some(&header)));
        assert!(!basic_matches("hook:other", Some(&header)));
        assert!(!basic_matches("hook:s3cret-pass", None));
        assert!(!basic_matches(
            "hook:s3cret-pass",
            Some("Bearer hook:s3cret-pass")
        ));
        // A variable that is not a user and a password lets nobody in.
        let header = format!("Basic {}", b64(b"justonevalue"));
        assert!(!basic_matches("justonevalue", Some(&header)));
    }

    #[test]
    fn a_token_is_checked_for_algorithm_signature_and_dates() {
        let key = b"phase76-signing-key";
        let hs256 = r#"{"alg":"HS256","typ":"JWT"}"#;
        let good = token(key, hs256, r#"{"sub":"caller","exp":2000}"#);
        let claims = jwt_claims(key, &good, 1_000).unwrap();
        assert_eq!(claims["sub"], "caller");
        // Out of date, not yet valid, signed with another key, or changed after signing.
        assert!(jwt_claims(key, &good, 2_000).is_none());
        let early = token(key, hs256, r#"{"nbf":5000}"#);
        assert!(jwt_claims(key, &early, 1_000).is_none());
        assert!(jwt_claims(key, &early, 4_950).is_some());
        assert!(jwt_claims(b"another-key", &good, 1_000).is_none());
        let (head, rest) = good.split_once('.').unwrap();
        let (_, signature) = rest.split_once('.').unwrap();
        let forged = format!(
            "{head}.{}.{signature}",
            b64(br#"{"sub":"admin","exp":2000}"#)
        );
        assert!(jwt_claims(key, &forged, 1_000).is_none());
        // A token that says it needs no signature, or names another algorithm.
        let unsigned = format!("{}.{}.", b64(br#"{"alg":"none"}"#), b64(br#"{"sub":"x"}"#));
        assert!(jwt_claims(key, &unsigned, 1_000).is_none());
        let other = token(key, r#"{"alg":"HS512"}"#, r#"{"sub":"x"}"#);
        assert!(jwt_claims(key, &other, 1_000).is_none());
        // A date that is not a number is not a date.
        let odd = token(key, hs256, r#"{"exp":"tomorrow"}"#);
        assert!(jwt_claims(key, &odd, 1_000).is_none());
        // No dates at all: valid while the key is.
        assert!(jwt_claims(key, &token(key, hs256, r#"{"sub":"x"}"#), 1_000).is_some());
        assert!(jwt_claims(b"", &good, 1_000).is_none());
        assert!(
            jwt_claims(key, "a.b", 1_000).is_none() && jwt_claims(key, "a.b.c.d", 1_000).is_none()
        );
    }

    /// RFC 4231, test case 2: a signature this code did not make.
    const KEY: &[u8] = b"Jefe";
    const BODY: &[u8] = b"what do ya want for nothing?";
    const HEX: &str = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";
    const BASE64: &str = "W9zBRr9gdU5qBCQmCJV1x1oAPwidJzmDnexYuWTsOEM=";

    #[test]
    fn a_body_signature_is_read_as_hex_or_base64_with_or_without_its_prefix() {
        for sent in [
            HEX.to_owned(),
            format!("sha256={HEX}"),
            format!("SHA256={}", HEX.to_ascii_uppercase()),
            format!("  sha256={HEX}  "),
            BASE64.to_owned(),
            format!("sha256={BASE64}"),
        ] {
            assert!(signature_matches(KEY, Some(&sent), BODY), "{sent}");
        }
    }

    #[test]
    fn a_body_signature_of_anything_else_is_refused() {
        // Another body, another key, no key, no header, an empty one.
        assert!(!signature_matches(
            KEY,
            Some(HEX),
            b"what do ya want for nothing"
        ));
        assert!(!signature_matches(KEY, Some(HEX), b""));
        assert!(!signature_matches(b"jefe", Some(HEX), BODY));
        assert!(!signature_matches(b"", Some(HEX), BODY));
        assert!(!signature_matches(KEY, None, BODY));
        assert!(!signature_matches(KEY, Some(""), BODY));
        assert!(!signature_matches(KEY, Some("sha256="), BODY));
        // One digit off, cut short, another digest's name, the key itself, far too long.
        let off = format!("{}4", &HEX[..63]);
        assert!(!signature_matches(KEY, Some(&off), BODY));
        assert!(!signature_matches(KEY, Some(&HEX[..62]), BODY));
        assert!(!signature_matches(KEY, Some(&format!("sha1={HEX}")), BODY));
        assert!(!signature_matches(KEY, Some("Jefe"), BODY));
        assert!(!signature_matches(KEY, Some(&HEX.repeat(4)), BODY));
        // The signature of an empty body is one too, and only of that.
        let empty = crate::channel_gateways::hmac_sha256(KEY, b"");
        let empty: String = empty.iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(signature_matches(KEY, Some(&empty), b""));
        assert!(!signature_matches(KEY, Some(&empty), BODY));
        // An empty key signs nothing: not even with the signature it would make.
        let keyless = crate::channel_gateways::hmac_sha256(b"", BODY);
        let keyless: String = keyless.iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(!signature_matches(b"", Some(&keyless), BODY));
    }

    /// Made with Python's `hmac` over `1800000000.<BODY>` and
    /// `v0:1800000000:<BODY>` under `KEY`, and the first under another key:
    /// signatures this code did not make.
    const AT: i64 = 1_800_000_000;
    const STRIPE_HEX: &str = "ab5a2e6f7ddd4f6783bae7a65618acf1b188b4ca973bbebbbdeb60024ee0f3f3";
    const SLACK_HEX: &str = "c11dec1d6fb106168e382b6708873d9e7435fef2ef08cc65fd6e303792231611";
    const OTHER_KEY_HEX: &str = "1085fdd22e55ae39ec13a326d42bcbf3da5247f08abe730be711cc044745f594";

    fn stripe(header: &str, now: i64) -> bool {
        timed_signature_matches(SignedTime::Stripe, KEY, Some(header), None, BODY, now)
    }

    fn slack(signature: &str, time: Option<&str>, now: i64) -> bool {
        timed_signature_matches(SignedTime::Slack, KEY, Some(signature), time, BODY, now)
    }

    #[test]
    fn a_time_signed_with_the_body_is_let_in_only_near_that_time() {
        let header = format!("t={AT},v1={STRIPE_HEX}");
        assert!(stripe(&header, AT));
        // Up to five minutes either way, and not a second more.
        assert!(stripe(&header, AT + SIGNED_TIME_TOLERANCE_S));
        assert!(stripe(&header, AT - SIGNED_TIME_TOLERANCE_S));
        assert!(!stripe(&header, AT + SIGNED_TIME_TOLERANCE_S + 1));
        assert!(!stripe(&header, AT - SIGNED_TIME_TOLERANCE_S - 1));
        assert!(!stripe(&header, AT + 86_400));
        // The same for the other form, whose time comes in a header of its own.
        let signature = format!("v0={SLACK_HEX}");
        let at = AT.to_string();
        assert!(slack(&signature, Some(&at), AT));
        assert!(slack(&signature, Some(&at), AT + SIGNED_TIME_TOLERANCE_S));
        assert!(!slack(
            &signature,
            Some(&at),
            AT + SIGNED_TIME_TOLERANCE_S + 1
        ));
        assert!(!slack(&signature, None, AT));
    }

    #[test]
    fn the_time_cannot_be_changed_without_the_signature_failing() {
        // A caught call sent again later with a fresh time: the signature was made for the old one.
        let later = AT + 3_600;
        assert!(!stripe(&format!("t={later},v1={STRIPE_HEX}"), later));
        assert!(!slack(
            &format!("v0={SLACK_HEX}"),
            Some(&later.to_string()),
            later
        ));
        // A time that is not plain seconds is not guessed at.
        for time in [
            "",
            " ",
            "+1800000000",
            "-1800000000",
            "1800000000.0",
            "1.8e9",
            "0x6b49d200",
            "18000000000000",
        ] {
            assert!(
                !stripe(&format!("t={time},v1={STRIPE_HEX}"), AT),
                "{time:?}"
            );
        }
        for time in ["", "+1800000000", "1800000000.0", "now"] {
            assert!(
                !slack(&format!("v0={SLACK_HEX}"), Some(time), AT),
                "{time:?}"
            );
        }
        // Two times in one header, or none.
        assert!(!stripe(&format!("t={AT},t={AT},v1={STRIPE_HEX}"), AT));
        assert!(!stripe(&format!("v1={STRIPE_HEX}"), AT));
    }

    #[test]
    fn a_timed_signature_is_the_forms_own_and_of_this_body_and_key() {
        let header = format!("t={AT},v1={STRIPE_HEX}");
        let check = |key: &[u8], header: &str, body: &[u8]| {
            timed_signature_matches(SignedTime::Stripe, key, Some(header), None, body, AT)
        };
        assert!(check(KEY, &header, BODY));
        assert!(!check(KEY, &header, b"what do ya want for nothing"));
        assert!(!check(b"jefe", &header, BODY));
        assert!(!check(b"", &header, BODY));
        // An empty key signs nothing: not even with the signature it would make.
        let mut text = format!("{AT}.").into_bytes();
        text.extend_from_slice(BODY);
        let keyless: String = crate::channel_gateways::hmac_sha256(b"", &text)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(!check(b"", &format!("t={AT},v1={keyless}"), BODY));
        // While a secret is replaced, the old and the new signature come together: either lets in.
        assert!(stripe(
            &format!("t={AT},v1={OTHER_KEY_HEX},v1={STRIPE_HEX}"),
            AT
        ));
        assert!(stripe(&format!("t={AT}, v1={STRIPE_HEX} ,v0=ignored"), AT));
        assert!(!stripe(&format!("t={AT},v1={OTHER_KEY_HEX}"), AT));
        // Another scheme's field, no signature, too many, cut short, the body-only signature.
        assert!(!stripe(&format!("t={AT},v0={STRIPE_HEX}"), AT));
        assert!(!stripe(&format!("t={AT}"), AT));
        let many = format!("t={AT}{}", format!(",v1={STRIPE_HEX}").repeat(9));
        assert!(!stripe(&many, AT));
        assert!(!stripe(&format!("t={AT},v1={}", &STRIPE_HEX[..62]), AT));
        assert!(!stripe(&format!("t={AT},v1={HEX}"), AT));
        assert!(!stripe(STRIPE_HEX, AT));
        assert!(!stripe("", AT));
        // One form's signature is not the other's.
        let at = AT.to_string();
        assert!(!slack(&format!("v0={STRIPE_HEX}"), Some(&at), AT));
        assert!(!stripe(&format!("t={AT},v1={SLACK_HEX}"), AT));
        // The Slack form wants its prefix, and hex.
        assert!(!slack(SLACK_HEX, Some(&at), AT));
        assert!(!slack(&format!("v1={SLACK_HEX}"), Some(&at), AT));
        assert!(!slack("v0=", Some(&at), AT));
        // A signed time does not make the body-only check pass, nor the reverse.
        assert!(!signature_matches(KEY, Some(STRIPE_HEX), BODY));
        assert!(!signature_matches(KEY, Some(&header), BODY));
    }

    #[test]
    fn a_signed_time_goes_with_signature_sign_in_and_names_its_own_headers() {
        let timed = |form| WebhookOptions {
            auth: WebhookAuth::Signature,
            signature_time: Some(form),
            ..Default::default()
        };
        assert!(timed(SignedTime::Stripe).validate(true).is_ok());
        assert!(timed(SignedTime::Stripe).validate(false).is_err());
        assert_eq!(
            timed(SignedTime::Stripe).signature_header(),
            "stripe-signature"
        );
        assert_eq!(
            timed(SignedTime::Slack).signature_header(),
            "x-slack-signature"
        );
        let renamed = WebhookOptions {
            signature_header: Some("X-Signature".into()),
            ..timed(SignedTime::Stripe)
        };
        assert!(renamed.validate(true).is_err());
        let stray = WebhookOptions {
            auth: WebhookAuth::Jwt,
            signature_time: Some(SignedTime::Slack),
            ..Default::default()
        };
        assert!(stray.validate(true).is_err());
        let files = WebhookOptions {
            files: true,
            ..timed(SignedTime::Slack)
        };
        assert!(files.validate(true).is_err());
        // Written by name, and left out when the body alone is signed.
        assert_eq!(
            serde_json::to_string(&timed(SignedTime::Stripe)).unwrap(),
            r#"{"auth":"signature","signature_time":"stripe"}"#
        );
        assert!(
            serde_json::from_str::<WebhookOptions>(
                r#"{"auth":"signature","signature_time":"github"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn signature_sign_in_needs_a_secret_and_a_plain_header_and_takes_no_files() {
        let signed = |header: Option<&str>| WebhookOptions {
            auth: WebhookAuth::Signature,
            signature_header: header.map(str::to_owned),
            ..Default::default()
        };
        assert!(signed(None).validate(true).is_ok());
        assert_eq!(signed(None).signature_header(), "x-hub-signature-256");
        assert!(signed(None).validate(false).is_err());
        for name in ["X-Shopify-Hmac-Sha256", "Typeform-Signature", "x-signature"] {
            assert!(signed(Some(name)).validate(true).is_ok(), "{name}");
        }
        assert_eq!(
            signed(Some("X-Shopify-Hmac-Sha256")).signature_header(),
            "x-shopify-hmac-sha256"
        );
        for name in [
            "",
            "Authorization",
            "cookie",
            "X-Reddington-Secret",
            "Content-Type",
            "with space",
            "new\nline",
            "x_underscore",
            &"x".repeat(65),
        ] {
            assert!(signed(Some(name)).validate(true).is_err(), "{name:?}");
        }
        // The header is named only where it is used.
        let stray = WebhookOptions {
            signature_header: Some("X-Signature".into()),
            ..Default::default()
        };
        assert!(stray.validate(true).is_err());
        let with_files = WebhookOptions {
            files: true,
            ..signed(None)
        };
        assert!(
            with_files
                .validate(true)
                .unwrap_err()
                .to_string()
                .contains("files")
        );
        // Written as `signature`, and left out when it is the default.
        let text = serde_json::to_string(&signed(Some("X-Signature"))).unwrap();
        assert_eq!(
            text,
            r#"{"auth":"signature","signature_header":"X-Signature"}"#
        );
        assert_eq!(
            serde_json::to_string(&WebhookOptions::default()).unwrap(),
            "{}"
        );
    }
}
