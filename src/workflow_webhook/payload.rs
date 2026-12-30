use crate::model::{Error, Payload, Result, valid_id, validate_payload};
use serde::Deserialize;
use serde::de::{MapAccess, Visitor};
use serde_json::{Map, Number, Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;

pub const MAX_BODY_BYTES: usize = 60 * 1024;

pub(super) struct Delivery {
    pub key_digest: [u8; 32],
    pub body_digest: [u8; 32],
    pub input: Payload,
}

fn invalid() -> Error {
    Error::Invalid("invalid webhook event".into())
}

struct Object<'a>(BTreeMap<String, &'a RawValue>);

impl<'de> Deserialize<'de> for Object<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Object<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with unique member names")
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut members = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if members.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate member"));
                    }
                }
                Ok(Object(members))
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}

fn object(raw: &str, token: &str, depth: u8) -> Result<Map<String, Value>> {
    let Object(members) = serde_json::from_str(raw).map_err(|_| invalid())?;
    members
        .into_iter()
        .map(|(key, raw)| {
            if key.contains(token) {
                return Err(invalid());
            }
            Ok((key, value(raw.get(), token, depth + 1)?))
        })
        .collect()
}

fn value(raw: &str, token: &str, depth: u8) -> Result<Value> {
    if depth > 32 {
        return Err(invalid());
    }
    match raw.as_bytes().first() {
        Some(b'{') => object(raw, token, depth).map(Value::Object),
        Some(b'[') => {
            let items: Vec<&RawValue> = serde_json::from_str(raw).map_err(|_| invalid())?;
            items
                .into_iter()
                .map(|item| value(item.get(), token, depth + 1))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array)
        }
        Some(b'"') => {
            let text: String = serde_json::from_str(raw).map_err(|_| invalid())?;
            if text.contains(token) {
                return Err(invalid());
            }
            Ok(Value::String(text))
        }
        Some(b'-' | b'0'..=b'9') => {
            let number = if raw.contains(['.', 'e', 'E']) {
                Number::from_f64(raw.parse().map_err(|_| invalid())?).ok_or_else(invalid)?
            } else if raw.starts_with('-') {
                Number::from(raw.parse::<i64>().map_err(|_| invalid())?)
            } else {
                Number::from(raw.parse::<u64>().map_err(|_| invalid())?)
            };
            Ok(Value::Number(number))
        }
        _ => serde_json::from_str(raw).map_err(|_| invalid()),
    }
}

pub(super) fn event(body: &[u8], token: &str) -> Result<Map<String, Value>> {
    if body.len() > MAX_BODY_BYTES {
        return Err(Error::Invalid("webhook body exceeds 60 KiB".into()));
    }
    object(std::str::from_utf8(body).map_err(|_| invalid())?, token, 0)
}

pub(super) fn prepare(endpoint: &str, token: &str, key: &str, body: &[u8]) -> Result<Delivery> {
    if !valid_id(key) || key.contains(token) {
        return Err(Error::Invalid("invalid webhook idempotency key".into()));
    }
    let event = event(body, token)?;
    let input = [
        (
            "trigger".into(),
            json!({"kind":"webhook","endpoint":endpoint}),
        ),
        ("event".into(), Value::Object(event)),
    ]
    .into_iter()
    .collect();
    validate_payload(&input)?;
    let mut key_digest = Sha256::new();
    key_digest.update(b"reddington-webhook-key-v1\x00");
    key_digest.update(key.as_bytes());
    Ok(Delivery {
        key_digest: key_digest.finalize().into(),
        body_digest: Sha256::digest(body).into(),
        input,
    })
}
