//! A `curl` command read into the binding of an HTTP node.
//!
//! People paste a command from an API's documentation or from a browser's
//! "Copy as cURL". Such a command usually carries a credential, and a workflow
//! never stores one. So the reader leaves every credential out, says which one
//! by its name only, and never repeats its value: not in the binding, not in a
//! note and not in an error. What it hands back passes the same validation a
//! saved HTTP node passes.
//!
//! It reads the command as a POSIX shell would split it (quotes, `$'…'`,
//! backslashes, line continuations) and knows curl's options by name. An
//! option it does not know is refused by name rather than guessed at, because
//! a guess decides whether the next word is a value or the address.

use crate::model::{Error, Result};
use crate::model_providers::contains_secret_material;
use crate::workflow_http::{
    DEFAULT_TIMEOUT_MS, FormPart, HttpBinding, HttpMethod, MAX_PARTS, MAX_TIMEOUT_MS,
    MIN_TIMEOUT_MS,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::iter::Peekable;
use std::net::IpAddr;
use std::str::Chars;

/// The longest command that is read: twice the body an HTTP node may send.
pub const MAX_COMMAND: usize = 65_536;
const MAX_HEADERS: usize = 32;
const MAX_QUERY: usize = 32;
const MAX_NAME: usize = 64;
const MAX_VALUE: usize = 1_024;
const MAX_BODY: usize = 32_768;

fn invalid(message: &str) -> Error {
    Error::Invalid(message.into())
}

#[derive(Debug, PartialEq)]
struct Word {
    text: String,
    /// Any part of it stood in quotes: it is data, never a shell operator.
    quoted: bool,
}

fn unclosed() -> Error {
    invalid("a quote in the command is not closed")
}

fn skip_line_end(chars: &mut Peekable<Chars>) -> bool {
    match chars.peek() {
        Some('\n') => {
            chars.next();
            true
        }
        Some('\r') => {
            chars.next();
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            true
        }
        _ => false,
    }
}

fn hex(chars: &mut Peekable<Chars>, digits: usize) -> Option<char> {
    let mut value = 0u32;
    let mut read = 0;
    while read < digits {
        let Some(digit) = chars.peek().and_then(|c| c.to_digit(16)) else {
            break;
        };
        value = value * 16 + digit;
        chars.next();
        read += 1;
    }
    (read > 0).then(|| char::from_u32(value)).flatten()
}

/// The inside of `$'…'`, where a backslash starts an escape.
fn ansi_c(chars: &mut Peekable<Chars>, word: &mut String) -> Result<()> {
    loop {
        match chars.next().ok_or_else(unclosed)? {
            '\'' => return Ok(()),
            '\\' => match chars.next().ok_or_else(unclosed)? {
                'n' => word.push('\n'),
                't' => word.push('\t'),
                'r' => word.push('\r'),
                'x' => word.push(hex(chars, 2).ok_or_else(unclosed)?),
                'u' => word.push(hex(chars, 4).ok_or_else(unclosed)?),
                other @ ('\\' | '\'' | '"') => word.push(other),
                other => {
                    word.push('\\');
                    word.push(other);
                }
            },
            other => word.push(other),
        }
    }
}

/// The command split into words as a POSIX shell splits it.
fn words(command: &str) -> Result<Vec<Word>> {
    let mut out = Vec::new();
    let mut text = String::new();
    let (mut open, mut quoted) = (false, false);
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if !skip_line_end(&mut chars)
                    && let Some(next) = chars.next()
                {
                    text.push(next);
                    open = true;
                }
            }
            // The line continuations of PowerShell and of cmd.
            '`' | '^' if matches!(chars.peek(), Some('\n' | '\r')) => {
                skip_line_end(&mut chars);
            }
            '\'' => {
                (open, quoted) = (true, true);
                loop {
                    match chars.next().ok_or_else(unclosed)? {
                        '\'' => break,
                        other => text.push(other),
                    }
                }
            }
            '"' => {
                (open, quoted) = (true, true);
                loop {
                    match chars.next().ok_or_else(unclosed)? {
                        '"' => break,
                        '\\' => match chars.next().ok_or_else(unclosed)? {
                            kept @ ('"' | '\\' | '$' | '`') => text.push(kept),
                            '\n' => {}
                            other => {
                                text.push('\\');
                                text.push(other);
                            }
                        },
                        other => text.push(other),
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                (open, quoted) = (true, true);
                ansi_c(&mut chars, &mut text)?;
            }
            c if c.is_whitespace() => {
                if open {
                    out.push(Word {
                        text: std::mem::take(&mut text),
                        quoted,
                    });
                    (open, quoted) = (false, false);
                }
            }
            other => {
                text.push(other);
                open = true;
            }
        }
    }
    if open {
        out.push(Word { text, quoted });
    }
    Ok(out)
}

/// What an option does to the request.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Opt {
    Method,
    Header,
    Data,
    DataRaw,
    DataUrlencode,
    Json,
    Form,
    User,
    Bearer,
    Agent,
    Referer,
    Cookie,
    Url,
    UrlQuery,
    MaxTime,
    Range,
    Upload,
    /// Takes a value that does not change the request an HTTP node sends.
    Value,
    Get,
    Head,
    Insecure,
    Next,
    /// Takes no value and does not change the request.
    Flag,
}

impl Opt {
    fn takes_value(self) -> bool {
        !matches!(
            self,
            Self::Get | Self::Head | Self::Insecure | Self::Next | Self::Flag
        )
    }
}

#[rustfmt::skip]
const LONG_VALUES: &[&str] = &[
    "abstract-unix-socket", "alt-svc", "aws-sigv4", "cacert", "capath", "cert", "cert-type",
    "ciphers", "config", "connect-timeout", "connect-to", "continue-at", "cookie-jar",
    "create-file-mode", "crlfile", "curves", "delegation", "dns-servers", "doh-url",
    "dump-header", "engine", "etag-compare", "etag-save", "expect100-timeout",
    "happy-eyeballs-timeout-ms", "hostpubmd5", "hostpubsha256", "hsts", "interface",
    "ipfs-gateway", "keepalive-time", "key", "key-type", "libcurl", "limit-rate", "local-port",
    "login-options", "max-filesize", "max-redirs", "netrc-file", "noproxy", "output",
    "output-dir", "parallel-max", "pass", "pinnedpubkey", "preproxy", "proto", "proto-default",
    "proto-redir", "proxy", "proxy-header", "proxy-user", "rate", "request-target", "resolve",
    "retry", "retry-delay", "retry-max-time", "sasl-authzid", "service-name", "socks4",
    "socks4a", "socks5", "socks5-hostname", "speed-limit", "speed-time", "stderr", "time-cond",
    "tls-max", "tls13-ciphers", "trace", "trace-ascii", "trace-config", "unix-socket",
    "variable", "write-out",
];

#[rustfmt::skip]
const LONG_FLAGS: &[&str] = &[
    "anyauth", "basic", "compressed", "create-dirs", "digest", "disable", "fail", "fail-early",
    "fail-with-body", "globoff", "http0.9", "http1.0", "http1.1", "http2",
    "http2-prior-knowledge", "http3", "http3-only", "ignore-content-length", "include", "ipv4",
    "ipv6", "junk-session-cookies", "location", "location-trusted", "negotiate", "netrc",
    "netrc-optional", "ntlm", "parallel", "parallel-immediate", "path-as-is", "post301",
    "post302", "post303", "progress-bar", "raw", "remote-header-name", "remote-name",
    "remote-name-all", "show-error", "silent", "ssl", "ssl-allow-beast", "ssl-no-revoke",
    "ssl-reqd", "sslv2", "sslv3", "styled-output", "tcp-fastopen", "tcp-nodelay", "tlsv1",
    "tlsv1.0", "tlsv1.1", "tlsv1.2", "tlsv1.3", "tr-encoding", "verbose", "xattr",
];

fn long(name: &str) -> Option<Opt> {
    Some(match name {
        "request" => Opt::Method,
        "header" => Opt::Header,
        "data" | "data-ascii" | "data-binary" => Opt::Data,
        "data-raw" => Opt::DataRaw,
        "data-urlencode" => Opt::DataUrlencode,
        "json" => Opt::Json,
        "form" | "form-string" => Opt::Form,
        "user" => Opt::User,
        "oauth2-bearer" => Opt::Bearer,
        "user-agent" => Opt::Agent,
        "referer" => Opt::Referer,
        "cookie" => Opt::Cookie,
        "url" => Opt::Url,
        "url-query" => Opt::UrlQuery,
        "max-time" => Opt::MaxTime,
        "range" => Opt::Range,
        "upload-file" => Opt::Upload,
        "get" => Opt::Get,
        "head" => Opt::Head,
        "insecure" => Opt::Insecure,
        "next" => Opt::Next,
        name if LONG_VALUES.contains(&name) => Opt::Value,
        name if LONG_FLAGS.contains(&name) || name.starts_with("no-") => Opt::Flag,
        _ => return None,
    })
}

fn short(letter: char) -> Option<Opt> {
    Some(match letter {
        'X' => Opt::Method,
        'H' => Opt::Header,
        'd' => Opt::Data,
        'F' => Opt::Form,
        'u' => Opt::User,
        'A' => Opt::Agent,
        'e' => Opt::Referer,
        'b' => Opt::Cookie,
        'm' => Opt::MaxTime,
        'r' => Opt::Range,
        'T' => Opt::Upload,
        'G' => Opt::Get,
        'I' => Opt::Head,
        'k' => Opt::Insecure,
        'o' | 'w' | 'x' | 'E' | 'c' | 'D' | 'C' | 'Y' | 'y' | 'z' | 'K' | 'U' | 'P' | 'Q' | 't' => {
            Opt::Value
        }
        'L' | 's' | 'S' | 'v' | 'i' | 'f' | 'g' | 'N' | 'O' | 'J' | '#' | '0' | '1' | '2' | '3'
        | '4' | '6' | 'n' | 'q' | 'l' | 'a' | 'B' | 'p' | 'R' | 'j' | 'M' | 'Z' => Opt::Flag,
        _ => return None,
    })
}

/// An option's name is repeated in a message only when it reads like one: a
/// value mistaken for an option is not.
fn unknown(option: &str) -> Error {
    let plain = option.len() <= 30
        && option
            .trim_start_matches('-')
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '#'));
    if plain {
        Error::Invalid(format!(
            "the option {option} is not one the importer knows; remove it and import again"
        ))
    } else {
        invalid("the command has an option the importer does not know; remove it and import again")
    }
}

/// What was read from the command, before it becomes a binding.
#[derive(Default)]
struct Read {
    urls: Vec<String>,
    method: Option<String>,
    headers: Vec<String>,
    data: Vec<String>,
    json: Vec<String>,
    query: Vec<String>,
    get: bool,
    forms: usize,
    /// The text parts of `-F`, as name and text.
    form_parts: Vec<(String, String)>,
    /// `-F name=@file` and `-F name=<file`: a file of the computer the command ran on.
    form_files: usize,
    /// `-F` parts with a type, a file name or headers of their own, or no name.
    form_odd: usize,
    files: usize,
    upload: bool,
    timeout_ms: Option<f64>,
    ignored: Vec<String>,
    left_out: Vec<Value>,
    credential: Option<Value>,
    notes: Vec<String>,
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[at], pair) {
            (_, Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                at += 1;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a header or a query parameter of this name carries a credential.
/// It errs on the side of leaving out: a harmless field left out is named and
/// can be typed back; a credential kept would be stored with the workflow.
fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    const EXACT: &[&str] = &[
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
        "key",
        "auth",
        "sig",
        "sid",
        "jwt",
        "pwd",
    ];
    const PARTS: &[&str] = &[
        "token",
        "secret",
        "passw",
        "apikey",
        "api-key",
        "api_key",
        "signature",
        "credential",
        "session",
    ];
    EXACT.contains(&name.as_str())
        || PARTS.iter().any(|part| name.contains(part))
        || name.starts_with("x-auth")
        || name.ends_with("-key")
        || name.ends_with("_key")
        || name.ends_with("appkey")
}

fn secret_value(value: &str) -> bool {
    let lowered = value.trim_start().to_ascii_lowercase();
    contains_secret_material(value)
        || lowered.contains("bearer ")
        || lowered.starts_with("basic ")
        || lowered.starts_with("token ")
}

impl Read {
    /// Each thing left out is named once, however often the command gives it.
    fn leave_out(&mut self, kind: &str, name: &str, reason: &str) {
        let entry = json!({ "kind": kind, "name": name, "reason": reason });
        if !self.left_out.contains(&entry) {
            self.left_out.push(entry);
        }
    }

    /// The first credential found says what to set up in its place.
    fn credential(&mut self, kind: &str, name: Option<&str>) {
        if self.credential.is_none() {
            let profile = match kind {
                "bearer" => Some("bearer_token"),
                "basic" => Some("basic_auth"),
                "header" => Some("api_key_header"),
                _ => None,
            };
            self.credential = Some(json!({ "kind": kind, "name": name, "profile_kind": profile }));
        }
    }

    fn apply(&mut self, option: Opt, shown: &str, value: Option<String>) -> Result<()> {
        let value = value.unwrap_or_default();
        match option {
            Opt::Method => self.method = Some(value.to_ascii_uppercase()),
            Opt::Header => self.headers.push(value),
            Opt::Data | Opt::DataRaw => {
                if option == Opt::Data && value.starts_with('@') {
                    self.files += 1;
                } else {
                    self.data.push(value);
                }
            }
            Opt::DataUrlencode => match value.split_once('=') {
                Some(("", content)) => self.data.push(encode(content)),
                Some((name, content)) => self.data.push(format!("{name}={}", encode(content))),
                None if value.contains('@') => self.files += 1,
                None => self.data.push(encode(&value)),
            },
            Opt::Json => {
                if value.starts_with('@') {
                    self.files += 1;
                } else {
                    self.json.push(value);
                }
            }
            Opt::Form => {
                self.forms += 1;
                // `--form-string` takes the text as written; `-F` reads a
                // leading @ or < as a file and a `;type=` as the part's type.
                let literal = shown.trim_start_matches('-') == "form-string";
                match value.split_once('=') {
                    Some(("", _)) => self.form_odd += 1,
                    Some((_, text)) if !literal && text.starts_with(['@', '<']) => {
                        self.form_files += 1
                    }
                    Some((_, text))
                        if !literal
                            && [";type=", ";filename=", ";headers=", ";encoder="]
                                .iter()
                                .any(|mark| text.contains(mark)) =>
                    {
                        self.form_odd += 1
                    }
                    Some((name, text)) => {
                        // curl drops one pair of double quotes around the text of -F.
                        let text = match text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
                            Some(inner) if !literal => inner,
                            _ => text,
                        };
                        self.form_parts.push((name.to_owned(), text.to_owned()));
                    }
                    None => self.form_odd += 1,
                }
            }
            Opt::User => {
                self.leave_out("user", "-u", "credential");
                self.credential("basic", None);
            }
            Opt::Bearer => {
                self.leave_out("user", "--oauth2-bearer", "credential");
                self.credential("bearer", None);
            }
            Opt::Agent => self.headers.push(format!("User-Agent: {value}")),
            Opt::Referer => self.headers.push(format!("Referer: {value}")),
            Opt::Cookie => {
                self.leave_out("header", "Cookie", "credential");
                self.credential("header", Some("Cookie"));
            }
            Opt::Url => self.urls.push(value),
            Opt::UrlQuery => self.query.push(value),
            Opt::MaxTime => {
                self.timeout_ms = Some(
                    value
                        .parse::<f64>()
                        .ok()
                        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                        .ok_or_else(|| invalid("the time limit (-m) is not a number of seconds"))?
                        * 1_000.0,
                )
            }
            Opt::Range => self.headers.push(format!("Range: bytes={value}")),
            Opt::Upload => {
                self.upload = true;
                self.files += 1;
            }
            Opt::Get => self.get = true,
            Opt::Head => {
                return Err(invalid(
                    "the command sends HEAD (-I), which an HTTP node does not send",
                ));
            }
            Opt::Insecure => self.notes.push(
                "The command skips the certificate check (-k). An HTTP node always checks it."
                    .into(),
            ),
            Opt::Next => {
                return Err(invalid(
                    "the command makes more than one request (--next); import one at a time",
                ));
            }
            Opt::Value | Opt::Flag => {
                if !self.ignored.iter().any(|known| known == shown) {
                    self.ignored.push(shown.to_owned());
                }
            }
        }
        Ok(())
    }
}

/// Unquoted `|`, `;`, `&&` end the command; `>` and `<` send the response
/// somewhere. Neither is part of the request.
fn without_shell(words: Vec<Word>, notes: &mut Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut cut = false;
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        if !word.quoted {
            if matches!(word.text.as_str(), "|" | "||" | "&&" | ";" | "&") {
                cut = true;
                break;
            }
            if matches!(word.text.as_str(), ">" | ">>" | "<" | "2>" | "2>>" | "&>") {
                words.next();
                cut = true;
                continue;
            }
            if word.text.starts_with('>')
                || word.text.starts_with("2>")
                || word.text.starts_with("&>")
            {
                cut = true;
                continue;
            }
        }
        out.push(word.text);
    }
    if cut {
        notes.push("What the command did with the response (|, >, &&) was left out.".into());
    }
    out
}

fn read(command: &str) -> Result<Read> {
    if command.len() > MAX_COMMAND {
        return Err(invalid(
            "the command is longer than the 64 KiB that are read",
        ));
    }
    if command.contains("^\"") {
        return Err(invalid(
            "this is a command for the Windows command prompt; copy it as cURL (bash) instead",
        ));
    }
    let mut read = Read::default();
    let mut words = without_shell(words(command)?, &mut read.notes)
        .into_iter()
        .peekable();
    // A prompt copied with the command.
    if words.peek().is_some_and(|word| word == "$" || word == ">") {
        words.next();
    }
    let program = words
        .next()
        .ok_or_else(|| invalid("there is no command to import"))?;
    let name = program.rsplit(['/', '\\']).next().unwrap_or("");
    if !matches!(name.to_ascii_lowercase().as_str(), "curl" | "curl.exe") {
        return Err(invalid("the text does not start with curl"));
    }
    let mut options = true;
    while let Some(word) = words.next() {
        if !options || !word.starts_with('-') || word == "-" {
            read.urls.push(word);
            continue;
        }
        if word == "--" {
            options = false;
            continue;
        }
        if let Some(rest) = word.strip_prefix("--") {
            let (name, attached) = match rest.split_once('=') {
                Some((name, value)) if long(name).is_some_and(Opt::takes_value) => {
                    (name, Some(value.to_owned()))
                }
                _ => (rest, None),
            };
            let option = long(name).ok_or_else(|| unknown(&format!("--{name}")))?;
            let shown = format!("--{name}");
            let value =
                match (option.takes_value(), attached) {
                    (true, Some(value)) => Some(value),
                    (true, None) => Some(words.next().ok_or_else(|| {
                        Error::Invalid(format!("the option {shown} has no value"))
                    })?),
                    (false, _) => None,
                };
            read.apply(option, &shown, value)?;
            continue;
        }
        // One or more short options in a word: `-sSL`, `-XPOST`.
        let letters: Vec<char> = word.chars().skip(1).collect();
        let mut at = 0;
        while at < letters.len() {
            let shown = format!("-{}", letters[at]);
            let option = short(letters[at]).ok_or_else(|| unknown(&shown))?;
            at += 1;
            if option.takes_value() {
                let attached: String = letters[at..].iter().collect();
                let value = if attached.is_empty() {
                    words
                        .next()
                        .ok_or_else(|| Error::Invalid(format!("the option {shown} has no value")))?
                } else {
                    attached
                };
                read.apply(option, &shown, Some(value))?;
                break;
            }
            read.apply(option, &shown, None)?;
        }
    }
    Ok(read)
}

/// Name and value of the parts of a query string, decoded.
fn pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once('=') {
            Some((name, value)) => (decode(name), decode(value)),
            None => (decode(part), String::new()),
        })
        .collect()
}

fn field_fits(name: &str, value: &str) -> bool {
    let plain = |text: &str, limit: usize| {
        !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
    };
    plain(name, MAX_NAME) && plain(value, MAX_VALUE)
}

fn private_host(host: &str) -> bool {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00
        }
        Err(_) => false,
    }
}

/// A long run of letters and digits in the path: a key or an identifier.
fn long_segment(path: &str) -> bool {
    path.split('/').any(|segment| {
        segment.len() >= 32
            && segment.chars().any(|c| c.is_ascii_digit())
            && segment.chars().any(|c| c.is_ascii_alphabetic())
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
    })
}

fn method_of(name: &str) -> Result<HttpMethod> {
    Ok(match name {
        "GET" => HttpMethod::Get,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        "HEAD" | "OPTIONS" | "TRACE" | "CONNECT" => {
            return Err(Error::Invalid(format!(
                "the command sends {name}, which an HTTP node does not send"
            )));
        }
        _ => return Err(invalid("the method after -X is not one an HTTP node sends")),
    })
}

/// A `curl` command as the binding of an HTTP node, with what was left out.
///
/// The answer holds `http` (a binding that passes `HttpBinding::validate`),
/// `left_out` (what was not imported, by name), `credential` (what to set up
/// in place of the first credential found, or null), `ignored` (options that
/// do not change the request) and `notes`.
pub fn import(command: &str) -> Result<Value> {
    let mut read = read(command)?;
    let url = match read.urls.len() {
        0 => return Err(invalid("the command names no address")),
        1 => read.urls.remove(0),
        _ => {
            return Err(invalid(
                "the command names more than one address; import one request at a time",
            ));
        }
    };
    let url = url.split('#').next().unwrap_or("").to_owned();
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest.to_owned()),
        None => {
            read.notes.push(
                "The address names no scheme; curl uses http:// for it, and so does the node."
                    .into(),
            );
            ("http".to_owned(), url.clone())
        }
    };
    if scheme != "http" && scheme != "https" {
        return Err(invalid("only http and https addresses can be imported"));
    }
    let (address, query) = match rest.split_once('?') {
        Some((address, query)) => (address.to_owned(), query.to_owned()),
        None => (rest, String::new()),
    };
    let (authority, path) = match address.find('/') {
        Some(at) => (address[..at].to_owned(), address[at..].to_owned()),
        None => (address, String::new()),
    };
    let host = match authority.rsplit_once('@') {
        Some((_, host)) => {
            read.leave_out("url", "user and password in the address", "credential");
            read.credential("basic", None);
            host.to_owned()
        }
        None => authority,
    };
    if host.is_empty() {
        return Err(invalid("the command names no address"));
    }
    let bare = if host.starts_with('[') {
        host.split(']').next().unwrap_or("").to_owned()
    } else {
        host.split(':').next().unwrap_or("").to_owned()
    };
    if private_host(&bare) {
        read.notes.push(
            "The address is on this machine or a private network: tick \"Allow private hosts\" for the node to call it."
                .into(),
        );
    }
    if long_segment(&path) {
        read.notes.push(
            "A long part of the address looks like a key or an identifier. A workflow stores the address as written: if it is a key, do not save it."
                .into(),
        );
    }

    // Headers.
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    let mut content_type: Option<String> = None;
    let mut accept = false;
    for line in std::mem::take(&mut read.headers) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        let lowered = name.to_ascii_lowercase();
        if name.is_empty() || value.is_empty() {
            continue;
        }
        if secret_name(name) || secret_value(value) {
            let kind = match (lowered.as_str(), value.to_ascii_lowercase()) {
                ("authorization", value) if value.starts_with("bearer ") => "bearer",
                ("authorization", value) if value.starts_with("basic ") => "basic",
                _ => "header",
            };
            // The name is repeated only when it is one: a header whose name
            // itself looks like key material is not named.
            let shown = if contains_secret_material(name) || name.len() > MAX_NAME {
                "a header"
            } else {
                name
            };
            read.leave_out("header", shown, "credential");
            read.credential(
                kind,
                (kind == "header" && shown != "a header").then_some(name),
            );
            continue;
        }
        if matches!(
            lowered.as_str(),
            "host" | "content-length" | "connection" | "accept-encoding" | "transfer-encoding"
        ) || name.starts_with(':')
        {
            read.leave_out("header", name, "set by the node");
            continue;
        }
        if !field_fits(name, value) {
            read.leave_out(
                "header",
                if name.len() <= MAX_NAME {
                    name
                } else {
                    "a header"
                },
                "too long",
            );
            continue;
        }
        match lowered.as_str() {
            "content-type" => content_type = Some(value.to_ascii_lowercase()),
            "accept" => accept = true,
            _ => {}
        }
        // One header of a name: the last one given, as written.
        headers.retain(|known, _| !known.eq_ignore_ascii_case(name));
        headers.insert(name.to_owned(), value.to_owned());
    }

    // Body, or data that -G moves into the address.
    let has_data = !read.data.is_empty() || !read.json.is_empty();
    let method = match &read.method {
        Some(name) => method_of(name)?,
        None if read.get => HttpMethod::Get,
        None if read.upload => HttpMethod::Put,
        None if has_data || read.forms > 0 || read.files > 0 => HttpMethod::Post,
        None => HttpMethod::Get,
    };
    let mut query_pairs = pairs(&query);
    for extra in std::mem::take(&mut read.query) {
        query_pairs.extend(pairs(&extra));
    }
    let mut body: Option<String> = None;
    let from_json = !read.json.is_empty();
    if read.get {
        for piece in read.data.drain(..).chain(read.json.drain(..)) {
            query_pairs.extend(pairs(&piece));
        }
    } else if has_data {
        let mut text = read.data.join("&");
        text.push_str(&read.json.concat());
        body = Some(text);
    }
    // The text parts of -F become the node's multipart form. A request has
    // one body: with data in the command too, the data is what is kept.
    let mut body_multipart: Vec<FormPart> = Vec::new();
    if read.forms > 0 && (has_data || read.get) {
        read.leave_out(
            "form",
            "-F",
            "the command also sends data, and a request has one body",
        );
    } else if read.forms > 0 {
        for (name, text) in std::mem::take(&mut read.form_parts) {
            let part = FormPart {
                name,
                value: Some(text),
                file_id: None,
                filename: None,
                content_type: None,
            };
            let secret = secret_name(&part.name) || part.value.as_deref().is_some_and(secret_value);
            if secret {
                read.leave_out(
                    "form",
                    "a part of the form",
                    "it holds what looks like a credential",
                );
            } else if part.validate().is_err() {
                read.leave_out(
                    "form",
                    "a part of the form",
                    "its name or text cannot be sent as a part",
                );
            } else {
                body_multipart.push(part);
            }
        }
        if body_multipart.len() > MAX_PARTS {
            return Err(invalid(
                "the command has more than the 16 parts an HTTP node sends",
            ));
        }
        if read.form_files > 0 {
            read.leave_out(
                "file",
                "-F name=@file",
                "a file of the computer the command ran on is not imported: add the part with the id of a File Vault file",
            );
        }
        if read.form_odd > 0 {
            read.leave_out(
                "form",
                "-F",
                "a part with a type, a file name or headers of its own is not imported",
            );
        }
        // The form writes its own Content-Type, with the boundary of what is sent.
        if !body_multipart.is_empty() {
            headers.retain(|name, _| !name.eq_ignore_ascii_case("content-type"));
        }
    }
    if read.files > 0 {
        read.leave_out("file", "@file", "an HTTP node does not read files");
    }
    let mut body_json = None;
    let mut body_text = None;
    if let Some(text) = body {
        if text.len() > MAX_BODY {
            return Err(invalid(
                "the body is larger than the 32 KiB an HTTP node sends",
            ));
        }
        if contains_secret_material(&text) {
            read.leave_out("body", "the body", "it holds what looks like a credential");
        } else {
            let says_json = content_type
                .as_deref()
                .is_some_and(|kind| kind.contains("json"));
            let parsed = serde_json::from_str::<Value>(&text).ok();
            match parsed {
                Some(value) if says_json || from_json => body_json = Some(value),
                Some(value)
                    if content_type.is_none() && (value.is_object() || value.is_array()) =>
                {
                    read.notes.push(
                        "The command names no Content-Type and its body is JSON: the node sends it as JSON."
                            .into(),
                    );
                    body_json = Some(value);
                }
                _ => {
                    if says_json || from_json {
                        read.notes.push(
                            "The body is marked as JSON and is not valid JSON: it was imported as text."
                                .into(),
                        );
                    }
                    if content_type.is_none() && headers.len() < MAX_HEADERS {
                        // What curl sends for -d, and what the node would not send by itself.
                        let kind = if from_json {
                            "application/json"
                        } else {
                            "application/x-www-form-urlencoded"
                        };
                        headers.insert("Content-Type".into(), kind.into());
                    }
                    body_text = Some(text);
                }
            }
        }
    }
    if from_json && !accept && headers.len() < MAX_HEADERS {
        headers.insert("Accept".into(), "application/json".into());
    }
    if headers.len() > MAX_HEADERS {
        return Err(invalid(
            "the command has more than the 32 headers an HTTP node sends",
        ));
    }

    // Query: credentials out, the rest as fields when they fit, else in the address.
    let mut named = Vec::new();
    query_pairs.retain(|(name, value)| {
        let secret = secret_name(name) || secret_value(value);
        if secret {
            named.push(if contains_secret_material(name) || name.len() > MAX_NAME {
                "a parameter".to_owned()
            } else {
                name.clone()
            });
        }
        !secret
    });
    for name in &named {
        read.leave_out("query", name, "credential");
        read.credential("query", (name != "a parameter").then_some(name));
    }
    let unique = query_pairs
        .iter()
        .map(|(name, _)| name)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        == query_pairs.len();
    let as_fields = unique
        && query_pairs.len() <= MAX_QUERY
        && query_pairs
            .iter()
            .all(|(name, value)| field_fits(name, value));
    let mut address = format!("{scheme}://{host}{path}");
    let mut query_params = BTreeMap::new();
    if as_fields {
        query_params.extend(query_pairs);
    } else if !query_pairs.is_empty() {
        address.push('?');
        address.push_str(
            &query_pairs
                .iter()
                .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
                .collect::<Vec<_>>()
                .join("&"),
        );
        read.notes.push(
            "The query has a repeated or empty field, so it stays in the address as written."
                .into(),
        );
    }

    let timeout_ms = match read.timeout_ms {
        None => DEFAULT_TIMEOUT_MS,
        Some(asked) => {
            let asked = asked.round() as u64;
            let kept = asked.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);
            if kept != asked {
                read.notes.push(format!(
                    "The time limit was set to {kept} ms: an HTTP node waits from {MIN_TIMEOUT_MS} to {MAX_TIMEOUT_MS} ms."
                ));
            }
            kept
        }
    };

    let binding = HttpBinding {
        method,
        url: address,
        headers,
        query_params,
        body_json,
        body_text,
        body_form: BTreeMap::new(),
        body_multipart,
        auth_env_var: None,
        credential_profile_id: None,
        timeout_ms,
        allow_private_hosts: false,
        max_mutating_items: None,
        pagination: None,
        response_file: None,
    };
    // Nothing a saved workflow would refuse is handed back.
    binding.validate()?;
    let templated = |text: &str| text.contains("{{");
    if templated(&binding.url)
        || binding.headers.values().any(|value| templated(value))
        || binding.query_params.values().any(|value| templated(value))
        || binding.body_text.as_deref().is_some_and(templated)
        || binding
            .body_multipart
            .iter()
            .any(|part| part.value.as_deref().is_some_and(templated))
        || binding
            .body_json
            .as_ref()
            .is_some_and(|body| templated(&body.to_string()))
    {
        read.notes.push(
            "The request holds {{ }}, which a node reads as an expression, not as text.".into(),
        );
    }
    Ok(json!({
        "http": binding,
        "left_out": read.left_out,
        "credential": read.credential,
        "ignored": read.ignored,
        "notes": read.notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(command: &str) -> Vec<String> {
        words(command)
            .unwrap()
            .into_iter()
            .map(|word| word.text)
            .collect()
    }

    #[test]
    fn a_command_is_split_as_a_shell_splits_it() {
        assert_eq!(
            texts("curl 'a b' \"c \\\"d\\\" $e\" f\\ g $'h\\ni\\x21\\u00e9' ''"),
            ["curl", "a b", "c \"d\" $e", "f g", "h\ni!é", ""]
        );
        // Line continuations of bash, PowerShell and cmd.
        assert_eq!(
            texts("curl \\\n -s `\r\n -S ^\n x"),
            ["curl", "-s", "-S", "x"]
        );
        // A backslash in double quotes stays unless it escapes something.
        assert_eq!(texts(r#"curl "a\nb""#), ["curl", "a\\nb"]);
        for open in ["curl 'x", "curl \"x", "curl $'x", "curl \"x\\"] {
            assert_eq!(words(open), Err(unclosed()), "{open}");
        }
    }

    #[test]
    fn a_plain_get_keeps_its_query_as_fields() {
        let read = import("curl 'https://api.example.com/v1/items?limit=10&q=red%20shoes+now' -H 'Accept: application/json' --compressed -sS").unwrap();
        assert_eq!(
            read["http"],
            json!({
                "method": "GET",
                "url": "https://api.example.com/v1/items",
                "headers": {"Accept": "application/json"},
                "query_params": {"limit": "10", "q": "red shoes now"},
                "timeout_ms": 10000,
                "allow_private_hosts": false,
            })
        );
        assert_eq!(read["ignored"], json!(["--compressed", "-s", "-S"]));
        assert_eq!(read["left_out"], json!([]));
        assert_eq!(read["credential"], Value::Null);
        assert_eq!(read["notes"], json!([]));
    }

    #[test]
    fn data_makes_a_post_and_json_is_sent_as_json() {
        let read = import(r#"curl -X POST https://api.example.com/v1/items -H "Content-Type: application/json" -d '{"name":"cup","tags":["a","b"],"n":2}'"#).unwrap();
        assert_eq!(read["http"]["method"], "POST");
        assert_eq!(
            read["http"]["body_json"],
            json!({"name": "cup", "tags": ["a", "b"], "n": 2})
        );
        assert_eq!(read["http"].get("body_text"), None);
        // No -X: data alone makes it a POST. No Content-Type: JSON is still sent as JSON, and said.
        let read =
            import(r#"curl https://api.example.com/v1/items --data-raw '{"name":"cup"}'"#).unwrap();
        assert_eq!(read["http"]["method"], "POST");
        assert_eq!(read["http"]["body_json"], json!({"name": "cup"}));
        assert!(
            read["notes"][0]
                .as_str()
                .unwrap()
                .contains("names no Content-Type")
        );
        // --json sets both headers, as curl does.
        let read = import(r#"curl --json '{"a":1}' https://api.example.com/x"#).unwrap();
        assert_eq!(read["http"]["body_json"], json!({"a": 1}));
        assert_eq!(
            read["http"]["headers"],
            json!({"Accept": "application/json"})
        );
        // Marked as JSON and not JSON: text, said.
        let read =
            import("curl https://api.example.com/x -H 'content-type: application/json' -d '{oops'")
                .unwrap();
        assert_eq!(read["http"]["body_text"], "{oops");
        assert!(
            read["notes"][0]
                .as_str()
                .unwrap()
                .contains("not valid JSON")
        );
    }

    #[test]
    fn form_data_is_joined_and_marked_as_curl_marks_it() {
        let read = import("curl https://api.example.com/login -d a=1 -d 'b=two words' --data-urlencode 'c=x&y z' --data-urlencode '=bare value'").unwrap();
        assert_eq!(read["http"]["method"], "POST");
        assert_eq!(
            read["http"]["body_text"],
            "a=1&b=two words&c=x%26y%20z&bare%20value"
        );
        assert_eq!(
            read["http"]["headers"],
            json!({"Content-Type": "application/x-www-form-urlencoded"})
        );
        // -G moves the data into the query.
        let read = import("curl -G https://api.example.com/search -d q=tea --data-urlencode 'near=são paulo' --url-query page=2").unwrap();
        assert_eq!(read["http"]["method"], "GET");
        assert_eq!(read["http"].get("body_text"), None);
        assert_eq!(
            read["http"]["query_params"],
            json!({"near": "são paulo", "page": "2", "q": "tea"})
        );
    }

    const SECRETS: &[&str] = &[
        "tok_live_9f8e7d6c5b4a",
        "hunter2-pass",
        "sess-4455667788",
        "key-AAAABBBBCCCC",
        "sig-00112233",
        "proxypass-zz",
        "inbody-778899",
    ];

    fn nothing_secret(value: &Value) {
        let text = value.to_string();
        for secret in SECRETS {
            assert!(!text.contains(secret), "{secret} is in {text}");
        }
    }

    #[test]
    fn credentials_are_left_out_and_named_never_repeated() {
        let read = import(
            "curl -u admin:hunter2-pass 'https://api.example.com/v1/me?api_key=key-AAAABBBBCCCC&fields=id&signature=sig-00112233' \
             -H 'Authorization: Bearer tok_live_9f8e7d6c5b4a' -H 'X-Api-Key: key-AAAABBBBCCCC' \
             -H 'X-Trace: on' -b 'session=sess-4455667788' -H 'Cookie: session=sess-4455667788' \
             -H 'X-Custom-Token: tok_live_9f8e7d6c5b4a' --proxy-user p:proxypass-zz -x http://proxy:8080",
        )
        .unwrap();
        nothing_secret(&read);
        assert_eq!(
            read["http"],
            json!({
                "method": "GET",
                "url": "https://api.example.com/v1/me",
                "headers": {"X-Trace": "on"},
                "query_params": {"fields": "id"},
                "timeout_ms": 10000,
                "allow_private_hosts": false,
            })
        );
        let names: Vec<(&str, &str)> = read["left_out"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["kind"].as_str().unwrap(),
                    item["name"].as_str().unwrap(),
                )
            })
            .collect();
        // In the order they are met: options first, then the address, then headers, then the query.
        assert_eq!(
            names,
            [
                ("user", "-u"),
                ("header", "Cookie"),
                ("header", "Authorization"),
                ("header", "X-Api-Key"),
                ("header", "X-Custom-Token"),
                ("query", "api_key"),
                ("query", "signature"),
            ]
        );
        // What to set up instead: the first credential found.
        assert_eq!(
            read["credential"],
            json!({"kind": "basic", "name": null, "profile_kind": "basic_auth"})
        );
        assert_eq!(read["ignored"], json!(["--proxy-user", "-x"]));

        let read = import("curl https://alice:hunter2-pass@api.example.com/x -H 'authorization: bearer tok_live_9f8e7d6c5b4a'").unwrap();
        nothing_secret(&read);
        assert_eq!(read["http"]["url"], "https://api.example.com/x");
        assert_eq!(
            read["left_out"],
            json!([
                {"kind": "url", "name": "user and password in the address", "reason": "credential"},
                {"kind": "header", "name": "authorization", "reason": "credential"},
            ])
        );
        assert_eq!(
            read["credential"],
            json!({"kind": "basic", "name": null, "profile_kind": "basic_auth"})
        );
        let read = import(
            "curl https://api.example.com/x -H 'authorization: bearer tok_live_9f8e7d6c5b4a'",
        )
        .unwrap();
        assert_eq!(
            read["credential"],
            json!({"kind": "bearer", "name": null, "profile_kind": "bearer_token"})
        );

        // A header that only looks harmless by its name, and a key in a query.
        let read = import("curl 'https://api.example.com/x?access_token=tok_live_9f8e7d6c5b4a' -H 'X-Forward: Bearer tok_live_9f8e7d6c5b4a'").unwrap();
        nothing_secret(&read);
        assert_eq!(read["http"].get("headers"), None);
        assert_eq!(read["http"].get("query_params"), None);
        assert_eq!(
            read["credential"],
            json!({"kind": "header", "name": "X-Forward", "profile_kind": "api_key_header"})
        );
        let read = import("curl 'https://api.example.com/x?access_token=tok_live_9f8e7d6c5b4a' --oauth2-bearer tok_live_9f8e7d6c5b4a").unwrap();
        nothing_secret(&read);
        assert_eq!(read["credential"]["kind"], "bearer");
        let read =
            import("curl 'https://api.example.com/x?access_token=tok_live_9f8e7d6c5b4a'").unwrap();
        nothing_secret(&read);
        assert_eq!(
            read["credential"],
            json!({"kind": "query", "name": "access_token", "profile_kind": null})
        );

        // A body with a key in it is left out whole.
        let read =
            import("curl https://api.example.com/x -d 'user=a&api_key=inbody-778899'").unwrap();
        nothing_secret(&read);
        assert_eq!(read["http"].get("body_text"), None);
        assert_eq!(read["left_out"][0]["name"], "the body");
        assert_eq!(read["http"]["method"], "POST");
    }

    #[test]
    fn an_error_never_repeats_what_was_pasted() {
        for command in [
            "curl https://api.example.com/x --weird-tok_live_9f8e7d6c5b4a!",
            "curl https://api.example.com/x -H 'Authorization: Bearer tok_live_9f8e7d6c5b4a",
            "curl https://api.example.com/x https://tok_live_9f8e7d6c5b4a.example.com/",
            "curl -X tok_live_9f8e7d6c5b4a https://api.example.com/x",
            "curl -m tok_live_9f8e7d6c5b4a https://api.example.com/x",
            "curl ftp://u:tok_live_9f8e7d6c5b4a@example.com/x",
            "tok_live_9f8e7d6c5b4a https://api.example.com/x",
        ] {
            let Err(Error::Invalid(message)) = import(command) else {
                panic!("imported: {command}");
            };
            assert!(!message.contains("tok_live"), "{message}");
        }
        // An option that reads like one is named.
        assert_eq!(
            import("curl --frobnicate https://api.example.com/x"),
            Err(Error::Invalid(
                "the option --frobnicate is not one the importer knows; remove it and import again"
                    .into()
            ))
        );
        assert_eq!(
            import("curl -H"),
            Err(Error::Invalid("the option -H has no value".into()))
        );
    }

    #[test]
    fn what_a_node_cannot_send_is_refused_or_left_out_by_name() {
        for (command, part) in [
            ("curl -I https://api.example.com/x", "HEAD"),
            ("curl -X OPTIONS https://api.example.com/x", "OPTIONS"),
            (
                "curl https://a.example.com/x --next https://b.example.com/y",
                "more than one request",
            ),
            (
                "curl https://a.example.com/x https://b.example.com/y",
                "more than one address",
            ),
            ("curl -s", "names no address"),
            ("wget https://api.example.com/x", "does not start with curl"),
            ("", "no command"),
            ("curl ftp://example.com/x", "only http and https"),
            (
                "curl ^\"https://api.example.com/x^\" ^\n -H ^\"a: b^\"",
                "Windows command prompt",
            ),
        ] {
            let Err(Error::Invalid(message)) = import(command) else {
                panic!("imported: {command}");
            };
            assert!(message.contains(part), "{command}: {message}");
        }
        let read = import("curl https://api.example.com/upload -F 'file=@a.png' -F name=x -d @body.json -T report.pdf").unwrap();
        assert_eq!(read["http"]["method"], "PUT");
        assert_eq!(read["http"].get("body_text"), None);
        // The text part of the form is kept; the files of that computer are not.
        assert_eq!(
            read["http"]["body_multipart"],
            json!([{"name": "name", "value": "x"}])
        );
        assert_eq!(
            read["left_out"],
            json!([
                {"kind": "file", "name": "-F name=@file", "reason": "a file of the computer the command ran on is not imported: add the part with the id of a File Vault file"},
                {"kind": "file", "name": "@file", "reason": "an HTTP node does not read files"},
            ])
        );
        let long = format!(
            "curl https://api.example.com/x -d '{}'",
            "a".repeat(MAX_BODY + 1)
        );
        assert!(
            matches!(import(&long), Err(Error::Invalid(message)) if message.contains("32 KiB"))
        );
        assert!(
            matches!(import(&"x".repeat(MAX_COMMAND + 1)), Err(Error::Invalid(message)) if message.contains("64 KiB"))
        );
    }

    #[test]
    fn the_text_parts_of_a_form_become_the_multipart_body() {
        let read = import(
            "curl https://api.example.com/v1/files -H 'Content-Type: multipart/form-data' \\
             -F purpose=assistants -F 'note=\"two words\"' --form-string 'raw=@not-a-file' \\
             -F 'file=@report.pdf;type=application/pdf' -F 'meta={\"a\":1};type=application/json'",
        )
        .unwrap();
        assert_eq!(read["http"]["method"], "POST");
        assert_eq!(
            read["http"]["body_multipart"],
            json!([
                {"name": "purpose", "value": "assistants"},
                {"name": "note", "value": "two words"},
                {"name": "raw", "value": "@not-a-file"},
            ])
        );
        // The form writes its own Content-Type: the one of the command is not kept.
        assert_eq!(read["http"].get("headers"), None);
        assert_eq!(read["http"].get("body_text"), None);
        let reasons: Vec<&str> = read["left_out"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        assert_eq!(reasons, ["-F name=@file", "-F"]);

        // A part that looks like a credential is left out; the others are kept.
        let read = import(
            "curl https://api.example.com/upload -F api_key=form-key-778899 -F title=Report",
        )
        .unwrap();
        nothing_secret(&read);
        assert_eq!(
            read["http"]["body_multipart"],
            json!([{"name": "title", "value": "Report"}])
        );
        assert_eq!(
            read["left_out"][0]["reason"],
            "it holds what looks like a credential"
        );

        // With data in the command too, the data is the body.
        let read = import("curl https://api.example.com/x -d a=1 -F b=2").unwrap();
        assert_eq!(read["http"]["body_text"], "a=1");
        assert_eq!(read["http"].get("body_multipart"), None);
        assert_eq!(read["left_out"][0]["kind"], "form");

        let many: String = (0..17).map(|n| format!(" -F f{n}=v")).collect();
        let Err(Error::Invalid(message)) = import(&format!("curl https://api.example.com/x{many}"))
        else {
            panic!("17 parts were imported");
        };
        assert!(message.contains("16 parts"), "{message}");
    }

    #[test]
    fn browser_copies_and_short_forms_are_read() {
        // As a browser's "Copy as cURL (bash)" writes it.
        let read = import(
            "curl 'https://shop.example.com/api/cart' \\\n  -H 'accept: */*' \\\n  -H 'accept-language: pt-BR,pt;q=0.9' \\\n  -H 'content-type: application/json' \\\n  -H 'cookie: sid=sess-4455667788' \\\n  -H 'origin: https://shop.example.com' \\\n  -H 'sec-ch-ua: \"Chromium\";v=\"131\"' \\\n  -H 'Host: shop.example.com' \\\n  --data-raw $'{\"note\":\"it\\'s \\u00e9\"}' \\\n  --compressed --insecure | jq .items > out.json",
        )
        .unwrap();
        nothing_secret(&read);
        assert_eq!(read["http"]["method"], "POST");
        assert_eq!(read["http"]["body_json"], json!({"note": "it's é"}));
        assert_eq!(
            read["http"]["headers"],
            json!({
                "accept": "*/*",
                "accept-language": "pt-BR,pt;q=0.9",
                "content-type": "application/json",
                "origin": "https://shop.example.com",
                "sec-ch-ua": "\"Chromium\";v=\"131\"",
            })
        );
        let notes = read["notes"].to_string();
        assert!(
            notes.contains("left out") && notes.contains("always checks it"),
            "{notes}"
        );
        assert_eq!(
            read["left_out"][1],
            json!({"kind": "header", "name": "Host", "reason": "set by the node"})
        );

        // Short options joined, values attached, a prompt copied along.
        let read = import("$ curl -sSLXPUT -m2.5 -A agent/1 -e https://ref.example.com -r 0-99 --header=X-A:1 example.com/a?x=1&x=2").unwrap();
        assert_eq!(read["http"]["method"], "PUT");
        assert_eq!(read["http"]["url"], "http://example.com/a?x=1&x=2");
        assert_eq!(read["http"]["timeout_ms"], 2500);
        assert_eq!(
            read["http"]["headers"],
            json!({"Range": "bytes=0-99", "Referer": "https://ref.example.com", "User-Agent": "agent/1", "X-A": "1"})
        );
        let notes = read["notes"].to_string();
        assert!(
            notes.contains("names no scheme") && notes.contains("stays in the address"),
            "{notes}"
        );

        // The time limit is kept inside what a node waits.
        let read = import("curl --max-time 120 http://127.0.0.1:8080/health").unwrap();
        assert_eq!(read["http"]["timeout_ms"], 30000);
        assert_eq!(read["http"]["allow_private_hosts"], false);
        let notes = read["notes"].to_string();
        assert!(
            notes.contains("30000 ms") && notes.contains("Allow private hosts"),
            "{notes}"
        );
    }

    #[test]
    fn what_is_handed_back_is_what_a_saved_node_accepts() {
        for command in [
            "curl https://api.example.com/v1/items?limit=10",
            "curl https://api.example.com/x -d a=1",
            "curl https://api.example.com/x --json '[1,2]'",
            "curl -X DELETE https://api.example.com/x/9",
            "curl 'https://api.example.com/x?note={{input.a}}'",
        ] {
            let read = import(command).unwrap();
            let binding: HttpBinding = serde_json::from_value(read["http"].clone()).unwrap();
            binding.validate().unwrap();
        }
        let read = import("curl 'https://api.example.com/x?note={{input.a}}'").unwrap();
        assert!(read["notes"].to_string().contains("reads as an expression"));
        // A key inside the address cannot be told from an identifier: it is said, not removed.
        let read =
            import("curl https://api.example.com/hooks/T01ABCDEFGH9a8b7c6d5e4f3a2b1c0d9e8f7a6b")
                .unwrap();
        assert!(
            read["notes"]
                .to_string()
                .contains("looks like a key or an identifier")
        );
    }
}
