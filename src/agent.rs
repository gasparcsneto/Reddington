use crate::model::{Error, Result, valid_id};
use crate::skills::{SkillAttachment, SkillSelection};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

const MAX_TEXT: usize = 8_192;
const MAX_UPPERCASE_BYTES: usize = 2_048;
const MAX_SUM_ITEMS: usize = 128;
pub const MAX_MEMORIES_PER_PROFILE: u32 = 32;
pub const MAX_MEMORY_BYTES: usize = 4_096;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnRequest {
    pub request_key: String,
    pub input: String,
    pub recall_key: Option<String>,
    pub tool: Option<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillSelection>,
}

impl TurnRequest {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.request_key)
            || self.input.trim().is_empty()
            || self.input.len() > MAX_TEXT
        {
            return Err(Error::Invalid(
                "turn requires a valid request key and 1 to 8192 input bytes".into(),
            ));
        }
        if self.recall_key.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(Error::Invalid("invalid memory key".into()));
        }
        if let Some(selection) = &self.skill {
            selection.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnRecord {
    pub id: i64,
    pub profile: String,
    pub session: String,
    pub input: String,
    pub reply: AgentReply,
    pub created_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillSelection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentReply {
    pub provider: String,
    pub text: String,
    pub recalled: Option<MemoryNote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recalled_source: Option<RecalledMemory>,
    pub tool_result: Option<Value>,
    pub usage: Option<ProviderUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

pub struct TurnContext {
    pub input: String,
    pub recalled: Option<MemoryNote>,
    pub tool_result: Option<Value>,
    pub skill: Option<SkillAttachment>,
}

pub trait AgentProvider {
    /// The local transaction accepts only deterministic, side-effect-free providers.
    fn answer(&self, context: TurnContext) -> AgentReply;
}

pub struct DeterministicProvider;

impl DeterministicProvider {
    pub const ID: &str = "deterministic-local";
    pub const MAX_INPUT_BYTES: usize = MAX_TEXT;
}

impl AgentProvider for DeterministicProvider {
    fn answer(&self, context: TurnContext) -> AgentReply {
        AgentReply {
            provider: Self::ID.into(),
            text: format!("Recorded locally: {}", context.input),
            recalled: context.recalled,
            recalled_source: None,
            tool_result: context.tool_result,
            usage: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryNote {
    pub key: String,
    pub value: String,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecalledMemory {
    pub key: String,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<i64>,
}

impl From<&MemoryNote> for RecalledMemory {
    fn from(note: &MemoryNote) -> Self {
        Self {
            key: note.key.clone(),
            updated_ms: note.updated_ms,
            expires_ms: note.expires_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemorySearchPage {
    pub items: Vec<RecalledMemory>,
    pub next_after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryRetention {
    Until { expires_ms: i64 },
    UntilDeleted,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryUpdate {
    pub value: String,
    #[serde(default, deserialize_with = "deserialize_retention")]
    pub retention: Option<MemoryRetention>,
}

fn deserialize_retention<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<MemoryRetention>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
    enum Input {
        Until { expires_ms: i64 },
        UntilDeleted {},
    }
    Ok(Some(match Input::deserialize(deserializer)? {
        Input::Until { expires_ms } => MemoryRetention::Until { expires_ms },
        Input::UntilDeleted {} => MemoryRetention::UntilDeleted,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub id: String,
    pub argument: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolDescriptor {
    pub id: &'static str,
    pub plugin: &'static str,
    pub description: &'static str,
    pub manifest_version: u16,
    pub effect: &'static str,
    pub permission: &'static str,
    pub input_schema: ToolSchema,
    pub output_schema: ToolSchema,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum ToolSchema {
    Scalar {
        #[serde(rename = "type")]
        kind: &'static str,
    },
    BoundedArray {
        #[serde(rename = "type")]
        kind: &'static str,
        #[serde(rename = "maxItems")]
        max_items: usize,
        items: &'static ToolSchema,
    },
}

pub trait ToolPlugin: Sync {
    fn tools(&self) -> &'static [ToolDescriptor];
    fn execute(&self, call: &ToolCall) -> Result<Value>;
}

struct CoreTools;

impl ToolPlugin for CoreTools {
    fn tools(&self) -> &'static [ToolDescriptor] {
        &[
            ToolDescriptor {
                id: "text.uppercase",
                plugin: "core",
                description: "Uppercase a short string",
                manifest_version: 1,
                effect: "pure",
                permission: "local:pure",
                input_schema: ToolSchema::Scalar { kind: "string" },
                output_schema: ToolSchema::Scalar { kind: "string" },
            },
            ToolDescriptor {
                id: "math.sum",
                plugin: "core",
                description: "Sum up to 128 signed integers",
                manifest_version: 1,
                effect: "pure",
                permission: "local:pure",
                input_schema: ToolSchema::BoundedArray {
                    kind: "array",
                    max_items: MAX_SUM_ITEMS,
                    items: &ToolSchema::Scalar { kind: "integer" },
                },
                output_schema: ToolSchema::Scalar { kind: "integer" },
            },
        ]
    }

    fn execute(&self, call: &ToolCall) -> Result<Value> {
        match call.id.as_str() {
            "text.uppercase" => {
                let input = call
                    .argument
                    .as_str()
                    .filter(|text| text.len() <= MAX_UPPERCASE_BYTES)
                    .ok_or_else(|| {
                        Error::Invalid("uppercase requires a string of up to 2048 bytes".into())
                    })?;
                Ok(json!(input.to_uppercase()))
            }
            "math.sum" => {
                let values = call
                    .argument
                    .as_array()
                    .filter(|values| values.len() <= MAX_SUM_ITEMS)
                    .ok_or_else(|| Error::Invalid("sum requires up to 128 integers".into()))?;
                let mut output = 0_i64;
                for value in values {
                    let integer = value
                        .as_i64()
                        .ok_or_else(|| Error::Invalid("sum requires signed integers".into()))?;
                    output = output.checked_add(integer).ok_or_else(|| {
                        Error::Invalid("sum exceeded a signed 64-bit integer".into())
                    })?;
                }
                Ok(json!(output))
            }
            _ => Err(Error::Invalid("tool is not enabled".into())),
        }
    }
}

pub struct ToolRegistry<'a> {
    plugins: &'a [&'a dyn ToolPlugin],
}

impl ToolRegistry<'static> {
    pub fn local() -> Self {
        static PLUGINS: &[&dyn ToolPlugin] = &[&CoreTools];
        Self { plugins: PLUGINS }
    }
}

impl ToolRegistry<'_> {
    pub fn list(&self) -> Vec<ToolDescriptor> {
        self.plugins
            .iter()
            .flat_map(|plugin| plugin.tools().iter().cloned())
            .collect()
    }

    pub fn execute(&self, call: &ToolCall) -> Result<Value> {
        let plugin = self
            .plugins
            .iter()
            .find(|plugin| plugin.tools().iter().any(|tool| tool.id == call.id))
            .ok_or_else(|| Error::Invalid("tool is not enabled".into()))?;
        plugin.execute(call)
    }
}
