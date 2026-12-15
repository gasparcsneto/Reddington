//! Serve exactly one operator-pinned MCP discovery snapshot.
use crate::identity::{self, Access};
use axum::Json;
use axum::extract::Extension;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::sync::Arc;

const PROTOCOL: &str = "2025-11-25";
const MAX_SNAPSHOT: usize = 16_384;
const MAX_CATALOG_TOOLS: usize = 32;
const MAX_PEER_TOOLS: usize = 128;

pub type Config = Option<Arc<PinnedCatalog>>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    peer: String,
    protocol: String,
    tools: Vec<Tool>,
    denied: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    name: String,
    schema_sha256: String,
    permission: Permission,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Permission {
    Catalog,
}

#[derive(Serialize)]
pub struct PinnedCatalog {
    sha256: String,
    catalog: Catalog,
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_name(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

impl PinnedCatalog {
    pub fn load(authenticated: bool) -> Result<Config, Box<dyn std::error::Error>> {
        let (path, expected) = match (
            std::env::var_os("REDDINGTON_MCP_CATALOG"),
            std::env::var_os("REDDINGTON_MCP_CATALOG_SHA256"),
        ) {
            (None, None) => return Ok(None),
            (Some(path), Some(expected)) => (path, expected),
            _ => return Err("configure both the MCP catalog path and its SHA-256".into()),
        };
        if !authenticated {
            return Err("the MCP catalog requires operator authentication".into());
        }
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_file() || metadata.len() > MAX_SNAPSHOT as u64 {
            return Err("the MCP catalog must be a regular file of at most 16 KiB".into());
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take((MAX_SNAPSHOT + 1) as u64)
            .read_to_end(&mut bytes)?;
        let expected = expected.to_str().ok_or("invalid MCP catalog SHA-256")?;
        Ok(Some(Arc::new(Self::parse(&bytes, expected)?)))
    }

    fn parse(bytes: &[u8], expected: &str) -> Result<Self, &'static str> {
        if bytes.len() > MAX_SNAPSHOT || !valid_digest(expected) {
            return Err("invalid MCP catalog size or SHA-256");
        }
        if format!("{:x}", Sha256::digest(bytes)) != expected {
            return Err("MCP catalog does not match its pinned SHA-256");
        }
        let catalog: Catalog =
            serde_json::from_slice(bytes).map_err(|_| "invalid MCP catalog format")?;
        if catalog.protocol != PROTOCOL
            || !valid_name(&catalog.peer)
            || !(1..=MAX_CATALOG_TOOLS).contains(&catalog.tools.len())
            || catalog.denied > MAX_PEER_TOOLS - catalog.tools.len()
        {
            return Err("invalid MCP catalog metadata");
        }

        let mut names = HashSet::new();
        for tool in &catalog.tools {
            if !valid_name(&tool.name)
                || !valid_digest(&tool.schema_sha256)
                || !names.insert(&tool.name)
            {
                return Err("invalid or repeated MCP catalog tool");
            }
        }
        Ok(Self {
            sha256: expected.into(),
            catalog,
        })
    }
}

pub async fn read(
    Extension(access): Extension<Access>,
    Extension(catalog): Extension<Config>,
) -> Response {
    if !access.authenticated_operator() {
        return identity::failure(
            StatusCode::UNAUTHORIZED,
            "Sign in as an operator to view the MCP catalog",
        );
    }
    Json(catalog.as_deref()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn catalog() -> Value {
        json!({
            "peer": "fixture",
            "protocol": PROTOCOL,
            "tools": [
                { "name": "text.echo", "schema_sha256": "a".repeat(64), "permission": "catalog" }
            ],
            "denied": 1
        })
    }

    fn valid(value: &Value) -> bool {
        let data = serde_json::to_vec(value).unwrap();
        PinnedCatalog::parse(&data, &format!("{:x}", Sha256::digest(&data))).is_ok()
    }

    #[test]
    fn only_reviewed_snapshot_bytes_are_accepted() {
        let data = serde_json::to_vec(&catalog()).unwrap();
        let pin = format!("{:x}", Sha256::digest(&data));
        assert!(PinnedCatalog::parse(&data, &pin).is_ok());
        let mut changed = data.clone();
        changed.push(b' ');
        assert!(PinnedCatalog::parse(&changed, &pin).is_err());
    }

    #[test]
    fn pinned_data_still_requires_exact_protocol_and_catalog_scope() {
        let mut data = catalog();
        data["protocol"] = json!("2025-03-26");
        assert!(!valid(&data));
        let mut data = catalog();
        data["tools"][0]["permission"] = json!("execute");
        assert!(!valid(&data));
        let mut data = catalog();
        data["tools"][0]["description"] = json!("unexpected text");
        assert!(!valid(&data));
        let mut data = catalog();
        let repeated = data["tools"][0].clone();
        data["tools"].as_array_mut().unwrap().push(repeated);
        assert!(!valid(&data));
        let mut data = catalog();
        data["denied"] = json!(128);
        assert!(!valid(&data));
    }
}
