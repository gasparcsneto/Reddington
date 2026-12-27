//! Hashes, keyed hashes and text encodings for the transform node.
//!
//! Only what the crate's dependencies give: SHA-256, SHA-384 and SHA-512.
//! MD5 and SHA-1 are not here.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha384, Sha512};

const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HashAlgorithm {
    Sha256,
    Sha384,
    Sha512,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestEncoding {
    Hex,
    Base64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    Base64Encode,
    Base64Decode,
    Base64urlEncode,
    Base64urlDecode,
    HexEncode,
    HexDecode,
    UrlEncode,
    UrlDecode,
}

impl HashAlgorithm {
    fn block(self) -> usize {
        match self {
            Self::Sha256 => 64,
            Self::Sha384 | Self::Sha512 => 128,
        }
    }

    pub fn digest(self, message: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha256 => Sha256::digest(message).to_vec(),
            Self::Sha384 => Sha384::digest(message).to_vec(),
            Self::Sha512 => Sha512::digest(message).to_vec(),
        }
    }

    /// HMAC (RFC 2104) with this hash.
    pub fn hmac(self, key: &[u8], message: &[u8]) -> Vec<u8> {
        let mut block = vec![0u8; self.block()];
        if key.len() > block.len() {
            let short = self.digest(key);
            block[..short.len()].copy_from_slice(&short);
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let mut inner: Vec<u8> = block.iter().map(|byte| byte ^ 0x36).collect();
        inner.extend_from_slice(message);
        let mut outer: Vec<u8> = block.iter().map(|byte| byte ^ 0x5c).collect();
        outer.extend_from_slice(&self.digest(&inner));
        self.digest(&outer)
    }
}

impl DigestEncoding {
    pub fn write(self, bytes: &[u8]) -> String {
        match self {
            Self::Hex => hex_encode(bytes),
            Self::Base64 => base64_encode(bytes, STANDARD, true),
        }
    }
}

/// Decodes base64 in either alphabet, with or without padding.
pub fn base64_any(text: &str) -> Option<Vec<u8>> {
    base64_decode(text, URL_SAFE).or_else(|| base64_decode(text, STANDARD))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

fn base64_encode(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 {
            if index <= chunk.len() {
                text.push(alphabet[(group >> (18 - 6 * index) & 63) as usize] as char);
            } else if pad {
                text.push('=');
            }
        }
    }
    text
}

/// Decodes with or without padding. Anything that is not the alphabet, or a
/// length no encoder produces, is refused.
fn base64_decode(text: &str, alphabet: &[u8; 64]) -> Option<Vec<u8>> {
    let text = text.trim().trim_end_matches('=');
    if text.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let (mut group, mut bits) = (0u32, 0u32);
    for symbol in text.bytes() {
        let value = alphabet.iter().position(|known| *known == symbol)? as u32;
        group = group << 6 | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((group >> bits & 0xff) as u8);
        }
    }
    // Left-over bits of a well-formed text are zero.
    (group & ((1 << bits) - 1) == 0).then_some(bytes)
}

fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn url_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let pair = text.get(at + 1..at + 3)?;
                out.push(u8::from_str_radix(pair, 16).ok()?);
                at += 3;
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    Some(out)
}

impl Codec {
    /// Applies the codec to a text. A decoder answers `None` for text it
    /// cannot read, and for bytes that are not UTF-8 text: a payload holds
    /// text, not arbitrary bytes.
    pub fn apply(self, text: &str) -> Option<String> {
        let decoded = match self {
            Self::Base64Encode => return Some(base64_encode(text.as_bytes(), STANDARD, true)),
            Self::Base64urlEncode => return Some(base64_encode(text.as_bytes(), URL_SAFE, false)),
            Self::HexEncode => return Some(hex_encode(text.as_bytes())),
            Self::UrlEncode => return Some(url_encode(text)),
            Self::Base64Decode => base64_decode(text, STANDARD)?,
            Self::Base64urlDecode => base64_decode(text, URL_SAFE)?,
            Self::HexDecode => hex_decode(text)?,
            Self::UrlDecode => url_decode(text)?,
        };
        String::from_utf8(decoded).ok()
    }
}

/// A random version-4 UUID from the system's random source.
pub fn uuid_v4() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = hex_encode(&bytes);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_match_the_published_vectors() {
        // FIPS 180-4 examples for "abc".
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha256.digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha384.digest(b"abc")),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha512.digest(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            DigestEncoding::Base64.write(&HashAlgorithm::Sha256.digest(b"abc")),
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        );
    }

    #[test]
    fn keyed_hashes_match_rfc_4231() {
        // Test case 2: a key shorter than the block.
        let (key, message) = (
            b"Jefe".as_slice(),
            b"what do ya want for nothing?".as_slice(),
        );
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha256.hmac(key, message)),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha384.hmac(key, message)),
            "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649"
        );
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha512.hmac(key, message)),
            "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
        );
        // Test case 6: a key longer than the block is hashed first.
        let key = [0xaau8; 131];
        let message = b"Test Using Larger Than Block-Size Key - Hash Key First";
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha256.hmac(&key, message)),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        assert_eq!(
            hex_encode(&HashAlgorithm::Sha512.hmac(&key, message)),
            "80b24263c7c1a3ebb71493c1dd7be8b49b46d1f41b4aeec1121b013783f8f3526b56d037e05f2598bd0fd2215d6a1e5295e64f73f63f0aec8b915a985d786598"
        );
    }

    #[test]
    fn encodings_go_there_and_back() {
        // RFC 4648 test vectors.
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(Codec::Base64Encode.apply(plain).as_deref(), Some(encoded));
            assert_eq!(Codec::Base64Decode.apply(encoded).as_deref(), Some(plain));
        }
        // Decoding accepts a text without its padding.
        assert_eq!(Codec::Base64Decode.apply("Zm9vYg").as_deref(), Some("foob"));
        let text = "ação? ~ 1+1=2 / ok";
        assert_eq!(
            Codec::Base64urlEncode.apply("\u{3ff}\u{3fe}?").as_deref(),
            Some("z7_Pvj8")
        );
        assert_eq!(
            Codec::Base64Encode.apply("\u{3ff}\u{3fe}?").as_deref(),
            Some("z7/Pvj8=")
        );
        assert_eq!(
            Codec::Base64urlDecode.apply("z7_Pvj8").as_deref(),
            Some("\u{3ff}\u{3fe}?")
        );
        assert_eq!(
            Codec::HexEncode.apply("ação").as_deref(),
            Some("61c3a7c3a36f")
        );
        assert_eq!(
            Codec::HexDecode.apply("61C3A7c3a36F").as_deref(),
            Some("ação")
        );
        assert_eq!(
            Codec::UrlEncode.apply(text).as_deref(),
            Some("a%C3%A7%C3%A3o%3F%20~%201%2B1%3D2%20%2F%20ok")
        );
        for codec in [
            (Codec::Base64Encode, Codec::Base64Decode),
            (Codec::Base64urlEncode, Codec::Base64urlDecode),
            (Codec::HexEncode, Codec::HexDecode),
            (Codec::UrlEncode, Codec::UrlDecode),
        ] {
            let encoded = codec.0.apply(text).unwrap();
            assert_eq!(codec.1.apply(&encoded).as_deref(), Some(text));
        }
        assert_eq!(Codec::UrlDecode.apply("a+b%20c").as_deref(), Some("a b c"));
    }

    #[test]
    fn a_decoder_refuses_what_it_cannot_read() {
        for (codec, bad) in [
            (Codec::Base64Decode, "Zm9v!"),
            (Codec::Base64Decode, "Zm9vY"),
            (Codec::Base64Decode, "Zh=="),
            (Codec::Base64Decode, "z7_Pvj8"),
            (Codec::Base64urlDecode, "z7/Pvj8="),
            (Codec::HexDecode, "abc"),
            (Codec::HexDecode, "zz"),
            (Codec::UrlDecode, "%"),
            (Codec::UrlDecode, "%4"),
            (Codec::UrlDecode, "%zz"),
            // Bytes that are not text.
            (Codec::HexDecode, "ff"),
            (Codec::Base64Decode, "/w=="),
            (Codec::UrlDecode, "%FF"),
        ] {
            assert_eq!(codec.apply(bad), None, "{codec:?} {bad}");
        }
    }

    #[test]
    fn a_uuid_is_version_4_and_new_each_time() {
        let first = uuid_v4().unwrap();
        let second = uuid_v4().unwrap();
        assert_ne!(first, second);
        for id in [first, second] {
            let parts: Vec<&str> = id.split('-').collect();
            assert_eq!(
                parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
                [8, 4, 4, 4, 12]
            );
            assert!(parts[2].starts_with('4'));
            assert!(matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
            assert!(
                id.bytes()
                    .all(|byte| byte == b'-' || byte.is_ascii_hexdigit())
            );
        }
    }
}
