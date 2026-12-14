//! Minimal, externally managed ACP handshake. No provider authentication or prompts.

use crate::model::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PROTOCOL_VERSION: u32 = 1;
const REQUEST_ID: i64 = 1;
pub const MAX_ACP_FRAME: usize = 65_536;

#[derive(Debug, Serialize, Deserialize)]
pub struct HermesCapabilities {
    pub protocol_version: u32,
    pub name: String,
    pub version: String,
    pub load_session: bool,
    pub image_prompt: bool,
}

pub fn initialize() -> Value {
    json!({
        "jsonrpc":"2.0","id":REQUEST_ID,"method":"initialize",
        "params":{
            "protocolVersion":PROTOCOL_VERSION,
            "clientInfo":{"name":"reddington","version":env!("CARGO_PKG_VERSION")},
            "clientCapabilities":{}
        }
    })
}

pub fn handshake(response: &[u8]) -> Result<HermesCapabilities> {
    if response.len() > MAX_ACP_FRAME {
        return Err(Error::Invalid("ACP handshake exceeds 64 KiB".into()));
    }
    let reply: Value = serde_json::from_slice(response)
        .map_err(|_| Error::Invalid("invalid ACP response JSON".into()))?;
    if reply["jsonrpc"] != "2.0"
        || reply["id"].as_i64() != Some(REQUEST_ID)
        || reply.get("error").is_some()
    {
        return Err(Error::Invalid(
            "ACP response does not match initialization".into(),
        ));
    }
    let result = &reply["result"];
    if result["protocolVersion"].as_u64() != Some(u64::from(PROTOCOL_VERSION))
        || result["agentInfo"]["name"] != "hermes-agent"
    {
        return Err(Error::Invalid(
            "unsupported ACP peer or protocol version".into(),
        ));
    }
    let version = result["agentInfo"]["version"]
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 80 && v.chars().all(|ch| !ch.is_control()))
        .ok_or_else(|| Error::Invalid("ACP peer did not provide a valid version".into()))?;
    let capabilities = &result["agentCapabilities"];
    Ok(HermesCapabilities {
        protocol_version: PROTOCOL_VERSION,
        name: "hermes-agent".into(),
        version: version.into(),
        load_session: capabilities["loadSession"].as_bool().unwrap_or(false),
        image_prompt: capabilities["promptCapabilities"]["image"]
            .as_bool()
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_projects_only_known_capabilities() {
        let response = json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentInfo":{"name":"hermes-agent","version":"1.0.3"},
            "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true}},
            "authMethods":[{"id":"fixture"}]}});
        let caps = handshake(response.to_string().as_bytes()).unwrap();
        assert!(caps.image_prompt && caps.load_session);
        assert!(
            !serde_json::to_string(&caps)
                .unwrap()
                .contains("authMethods")
        );
        assert_eq!(initialize()["method"], "initialize");
    }

    #[test]
    fn wrong_id_and_oversized_frames_are_rejected() {
        assert!(handshake(br#"{"jsonrpc":"2.0","id":2,"result":{}}"#).is_err());
        assert!(handshake(&vec![b' '; MAX_ACP_FRAME + 1]).is_err());
    }
}
