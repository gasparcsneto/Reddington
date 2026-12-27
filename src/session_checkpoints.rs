//! Persistent session checkpoints, teleport handoff, and portable redacted bundles.
use crate::agent_profiles::AgentProfile;
use crate::model::{Error, Node, Payload, Result, StartRun, Workflow, valid_id, valid_text};
use crate::model_providers::{
    Classification, Locality, ModelProvider, contains_secret_material, valid_env_name,
};
use crate::permission::{PermissionMode, is_plan};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workflow_nodes::{redact_value, reject_secret_value};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 30;
pub const IR_VERSION: u32 = 10;
pub const MAX_CHECKPOINTS: i64 = 512;
const MAX_LABEL: usize = 120;
const MAX_SUMMARY: usize = 4_096;
const MAX_KEYS: usize = 32;
const BUNDLE_KIND: &str = "reddington.teleport";

pub(crate) const SCHEMA: &str = "
CREATE TABLE session_checkpoints (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    workflow_id TEXT,
    workflow_revision INTEGER,
    run_id INTEGER,
    active_node_id TEXT,
    paused_node_id TEXT,
    agent_profile_id TEXT,
    provider_id TEXT,
    classification TEXT CHECK(classification IS NULL OR classification IN ('standard','abliterated')),
    locality TEXT CHECK(locality IS NULL OR locality IN ('local','cloud')),
    permission_mode TEXT NOT NULL CHECK(permission_mode IN ('manual','auto','plan','full_access')),
    state TEXT NOT NULL,
    variables TEXT NOT NULL,
    memory_keys TEXT NOT NULL,
    chat_summary TEXT,
    parent_checkpoint_id TEXT REFERENCES session_checkpoints(id),
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms >= created_ms)
);
CREATE INDEX session_checkpoints_workflow ON session_checkpoints(workflow_id, created_ms DESC);
CREATE TABLE side_chat_threads (
    id TEXT PRIMARY KEY,
    workflow_id TEXT,
    session_id TEXT,
    title TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms >= created_ms)
);
CREATE INDEX side_chat_threads_scope ON side_chat_threads(workflow_id, session_id, updated_ms DESC);
CREATE TABLE side_chat_messages (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES side_chat_threads(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK(role IN ('user','assistant','system')),
    content TEXT NOT NULL,
    created_ms INTEGER NOT NULL
);
CREATE INDEX side_chat_messages_thread ON side_chat_messages(thread_id, created_ms, id);
PRAGMA user_version=30;
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointAction {
    #[default]
    Save,
    Handoff,
}

impl CheckpointAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Handoff => "handoff",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointBinding {
    pub label: String,
    #[serde(default)]
    pub action: CheckpointAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_classification: Option<Classification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_locality: Option<Locality>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_keys: Option<Vec<String>>,
}

impl CheckpointBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.label, MAX_LABEL, false) || contains_secret_material(&self.label) {
            return Err(Error::Invalid("invalid checkpoint label".into()));
        }
        if let Some(provider) = &self.target_provider_id
            && !valid_id(provider)
        {
            return Err(Error::Invalid("invalid checkpoint target provider".into()));
        }
        if let Some(agent) = &self.target_agent_id
            && !valid_id(agent)
        {
            return Err(Error::Invalid("invalid checkpoint target agent".into()));
        }
        if let Some(keys) = &self.memory_keys
            && (keys.len() > MAX_KEYS
                || keys.iter().any(|key| !valid_id(key) && !key.contains(':')))
        {
            return Err(Error::Invalid("invalid checkpoint memory keys".into()));
        }
        if self.action == CheckpointAction::Handoff
            && self.target_provider_id.is_none()
            && self.target_agent_id.is_none()
            && self.target_classification.is_none()
            && self.target_locality.is_none()
        {
            return Err(Error::Invalid(
                "handoff checkpoints require a target provider, agent, classification, or locality"
                    .into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointDraft {
    pub label: String,
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub workflow_revision: Option<i64>,
    #[serde(default)]
    pub run_id: Option<i64>,
    #[serde(default)]
    pub active_node_id: Option<String>,
    #[serde(default)]
    pub paused_node_id: Option<String>,
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub classification: Option<Classification>,
    #[serde(default)]
    pub locality: Option<Locality>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub state: Option<Value>,
    #[serde(default)]
    pub variables: Option<Value>,
    #[serde(default)]
    pub memory_keys: Option<Vec<String>>,
    #[serde(default)]
    pub chat_summary: Option<String>,
    #[serde(default)]
    pub parent_checkpoint_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointUpdate {
    pub label: String,
    #[serde(default)]
    pub chat_summary: Option<String>,
    #[serde(default)]
    pub paused_node_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointQuery {
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeleportRequest {
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub classification: Option<Classification>,
    #[serde(default)]
    pub locality: Option<Locality>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub resume: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointView {
    pub id: String,
    pub label: String,
    pub workflow_id: Option<String>,
    pub workflow_revision: Option<i64>,
    pub run_id: Option<i64>,
    pub active_node_id: Option<String>,
    pub paused_node_id: Option<String>,
    pub agent_profile_id: Option<String>,
    pub provider_id: Option<String>,
    pub classification: Option<Classification>,
    pub locality: Option<Locality>,
    pub permission_mode: PermissionMode,
    pub state: Value,
    pub variables: Value,
    pub memory_keys: Vec<String>,
    pub chat_summary: Option<String>,
    pub parent_checkpoint_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TeleportResult {
    pub source: CheckpointView,
    pub checkpoint: CheckpointView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resumed_run_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSnapshot {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub classification: Classification,
    pub locality: Locality,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSnapshot {
    pub id: String,
    pub name: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    pub permission_mode: PermissionMode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeleportBundle {
    pub kind: String,
    pub schema_version: u32,
    pub checkpoint: CheckpointView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatCheckpointDraft {
    pub label: String,
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub chat_summary: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
}

impl CheckpointDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.label, MAX_LABEL, false) || contains_secret_material(&self.label) {
            return Err(Error::Invalid("invalid checkpoint label".into()));
        }
        if let Some(id) = &self.workflow_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid checkpoint workflow id".into()));
        }
        if let Some(id) = &self.active_node_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid checkpoint node id".into()));
        }
        if let Some(id) = &self.paused_node_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid checkpoint paused node id".into()));
        }
        if let Some(id) = &self.agent_profile_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid checkpoint agent id".into()));
        }
        if let Some(id) = &self.provider_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid checkpoint provider id".into()));
        }
        if let Some(id) = &self.parent_checkpoint_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid parent checkpoint id".into()));
        }
        if let Some(summary) = &self.chat_summary
            && (!valid_text(summary, MAX_SUMMARY, true) || contains_secret_material(summary))
        {
            return Err(Error::Invalid("invalid checkpoint chat summary".into()));
        }
        if let Some(state) = &self.state {
            reject_secret_value(state)?;
        }
        if let Some(variables) = &self.variables {
            reject_secret_value(variables)?;
        }
        if let Some(keys) = &self.memory_keys
            && keys.len() > MAX_KEYS
        {
            return Err(Error::Invalid("too many checkpoint memory keys".into()));
        }
        Ok(())
    }
}

fn classification_from(value: Option<String>) -> Result<Option<Classification>> {
    match value.as_deref() {
        None => Ok(None),
        Some("standard") => Ok(Some(Classification::Standard)),
        Some("abliterated") => Ok(Some(Classification::Abliterated)),
        Some(_) => Err(Error::Storage(
            "stored checkpoint classification is invalid".into(),
        )),
    }
}

fn locality_from(value: Option<String>) -> Result<Option<Locality>> {
    match value.as_deref() {
        None => Ok(None),
        Some("local") => Ok(Some(Locality::Local)),
        Some("cloud") => Ok(Some(Locality::Cloud)),
        Some(_) => Err(Error::Storage(
            "stored checkpoint locality is invalid".into(),
        )),
    }
}

fn classification_str(value: Option<Classification>) -> Option<&'static str> {
    value.map(|item| match item {
        Classification::Standard => "standard",
        Classification::Abliterated => "abliterated",
    })
}

fn locality_str(value: Option<Locality>) -> Option<&'static str> {
    value.map(|item| match item {
        Locality::Local => "local",
        Locality::Cloud => "cloud",
    })
}

fn encode_json(value: &Value) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Error::Invalid("invalid checkpoint JSON".into()))
}

fn decode_json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or(Value::Null)
}

/// A run's prompt as its checkpoint's summary: cut to what a summary holds,
/// without control characters, and with nothing that reads as a credential.
fn node_summary(prompt: &str) -> Option<String> {
    let mut summary = String::new();
    for character in crate::workspace_knowledge::redact_secrets(prompt.trim()).chars() {
        if character.is_control() && character != '\n' && character != '\t' {
            continue;
        }
        if summary.len() + character.len_utf8() > MAX_SUMMARY {
            break;
        }
        summary.push(character);
    }
    (!summary.trim().is_empty()
        && valid_text(&summary, MAX_SUMMARY, true)
        && !contains_secret_material(&summary))
    .then_some(summary)
}

fn redacted_json(value: Option<Value>) -> Value {
    redact_value(&value.unwrap_or_else(|| json!({})))
}

fn row_checkpoint(row: &Row<'_>) -> rusqlite::Result<CheckpointView> {
    let memory_keys: Vec<String> =
        serde_json::from_str(&row.get::<_, String>(14)?).unwrap_or_default();
    Ok(CheckpointView {
        id: row.get(0)?,
        label: row.get(1)?,
        workflow_id: row.get(2)?,
        workflow_revision: row.get(3)?,
        run_id: row.get(4)?,
        active_node_id: row.get(5)?,
        paused_node_id: row.get(6)?,
        agent_profile_id: row.get(7)?,
        provider_id: row.get(8)?,
        classification: classification_from(row.get(9)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        locality: locality_from(row.get(10)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
        permission_mode: PermissionMode::parse(&row.get::<_, String>(11)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        state: redact_value(&decode_json(&row.get::<_, String>(12)?)),
        variables: redact_value(&decode_json(&row.get::<_, String>(13)?)),
        memory_keys,
        chat_summary: row.get(15)?,
        parent_checkpoint_id: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
    })
}

const SELECT: &str = "SELECT id, label, workflow_id, workflow_revision, run_id, active_node_id,
    paused_node_id, agent_profile_id, provider_id, classification, locality, permission_mode,
    state, variables, memory_keys, chat_summary, parent_checkpoint_id, created_ms, updated_ms
    FROM session_checkpoints";

fn new_id(store: &SqliteStore, prefix: &str) -> Result<String> {
    let token: String =
        store
            .connection
            .query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
    Ok(format!("{prefix}-{token}"))
}

fn provider_snapshot(provider: &ModelProvider) -> ProviderSnapshot {
    ProviderSnapshot {
        id: provider.id.clone(),
        name: provider.name.clone(),
        kind: match provider.kind {
            crate::model_providers::ProviderKind::LlamaLocal => "llama_local".into(),
            crate::model_providers::ProviderKind::OpenaiCompatible => "openai_compatible".into(),
            crate::model_providers::ProviderKind::Acp => "acp".into(),
        },
        classification: provider.classification,
        locality: provider.locality,
        model_id: provider.model_id.clone(),
        api_key_env: provider.api_key_env.clone(),
        base_url: provider.base_url.clone(),
    }
}

fn agent_snapshot(profile: &AgentProfile) -> AgentSnapshot {
    AgentSnapshot {
        id: profile.id.clone(),
        name: profile.name.clone(),
        harness: profile.harness.clone(),
        provider_id: profile.provider_id.clone(),
        permission_mode: profile.permission_mode,
    }
}

fn bundle_contains_secret(bundle: &TeleportBundle) -> bool {
    let encoded = serde_json::to_string(bundle).unwrap_or_default();
    contains_secret_material(&encoded)
        || encoded.to_ascii_lowercase().contains("api_key=")
        || encoded.contains("Bearer ")
}

fn infer_binding(workflow: &Workflow) -> (Option<String>, Option<String>) {
    let mut provider = None;
    let mut agent = None;
    for node in &workflow.nodes {
        if let Some(binding) = &node.model {
            provider = Some(binding.provider_id.clone());
        }
        if let Some(binding) = &node.agent {
            if let Some(profile) = &binding.profile_id {
                agent = Some(profile.clone());
            }
            if let Some(id) = &binding.provider_id {
                provider = Some(id.clone());
            }
        }
        if let Some(id) = &node.agent_id {
            agent = Some(id.clone());
        }
    }
    (provider, agent)
}

fn payload_from_state(state: &Value) -> Payload {
    match state {
        Value::Object(map) => map.clone(),
        other => {
            let mut payload = Payload::new();
            payload.insert("checkpoint_state".into(), other.clone());
            payload
        }
    }
}

impl SqliteStore {
    pub fn list_session_checkpoints(&self, query: &CheckpointQuery) -> Result<Vec<CheckpointView>> {
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(query.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let limit = query.limit.unwrap_or(50).clamp(1, 100) as usize;
        let mut statement = self.connection.prepare(&format!(
            "{SELECT} WHERE COALESCE(workspace_id, 'default')=?1 ORDER BY created_ms DESC, id"
        ))?;
        let rows = statement.query_map([&workspace_id], row_checkpoint)?;
        let needle = query
            .query
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        let mut items = Vec::new();
        for row in rows {
            let item = row?;
            if let Some(workflow_id) = &query.workflow_id
                && item.workflow_id.as_deref() != Some(workflow_id)
            {
                continue;
            }
            if let Some(needle) = &needle {
                let haystack = format!(
                    "{} {} {} {} {}",
                    item.id,
                    item.label,
                    item.workflow_id.as_deref().unwrap_or(""),
                    item.provider_id.as_deref().unwrap_or(""),
                    item.agent_profile_id.as_deref().unwrap_or("")
                )
                .to_ascii_lowercase();
                if !haystack.contains(needle) {
                    continue;
                }
            }
            items.push(item);
            if items.len() >= limit {
                break;
            }
        }
        Ok(items)
    }

    pub fn session_checkpoint(&self, id: &str) -> Result<CheckpointView> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid checkpoint id".into()));
        }
        self.connection
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], row_checkpoint)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_session_checkpoint(
        &mut self,
        mut draft: CheckpointDraft,
        now: i64,
    ) -> Result<CheckpointView> {
        draft.validate()?;
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM session_checkpoints", [], |row| {
                    row.get(0)
                })?;
        if count >= MAX_CHECKPOINTS {
            return Err(Error::Capacity);
        }
        if let Some(parent) = &draft.parent_checkpoint_id {
            self.session_checkpoint(parent)?;
        }
        self.resolve_checkpoint_targets(&mut draft)?;
        let id = new_id(self, "ckpt")?;
        let permission = draft.permission_mode.unwrap_or(PermissionMode::Auto);
        let state = redacted_json(draft.state);
        let variables = redacted_json(draft.variables);
        let memory_keys = draft.memory_keys.unwrap_or_default();
        let workspace_id = if let Some(workflow_id) = &draft.workflow_id {
            self.workflow_workspace_id(workflow_id)
                .unwrap_or_else(|_| crate::studio_workspaces::DEFAULT_WORKSPACE.into())
        } else {
            crate::studio_workspaces::DEFAULT_WORKSPACE.into()
        };
        self.connection.execute(
            "INSERT INTO session_checkpoints(
                id,label,workflow_id,workflow_revision,run_id,active_node_id,paused_node_id,
                agent_profile_id,provider_id,classification,locality,permission_mode,state,variables,
                memory_keys,chat_summary,parent_checkpoint_id,created_ms,updated_ms,workspace_id
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?18,?19)",
            params![
                id,
                draft.label,
                draft.workflow_id,
                draft.workflow_revision,
                draft.run_id,
                draft.active_node_id,
                draft.paused_node_id,
                draft.agent_profile_id,
                draft.provider_id,
                classification_str(draft.classification),
                locality_str(draft.locality),
                permission.as_str(),
                encode_json(&state)?,
                encode_json(&variables)?,
                encode_json(&json!(memory_keys))?,
                draft.chat_summary,
                draft.parent_checkpoint_id,
                now,
                workspace_id
            ],
        )?;
        self.session_checkpoint(&id)
    }

    pub fn update_session_checkpoint(
        &mut self,
        id: &str,
        update: CheckpointUpdate,
        now: i64,
    ) -> Result<CheckpointView> {
        if !valid_text(&update.label, MAX_LABEL, false) || contains_secret_material(&update.label) {
            return Err(Error::Invalid("invalid checkpoint label".into()));
        }
        if let Some(summary) = &update.chat_summary
            && (!valid_text(summary, MAX_SUMMARY, true) || contains_secret_material(summary))
        {
            return Err(Error::Invalid("invalid checkpoint chat summary".into()));
        }
        if let Some(node) = &update.paused_node_id
            && !valid_id(node)
        {
            return Err(Error::Invalid("invalid checkpoint paused node id".into()));
        }
        let changed = self.connection.execute(
            "UPDATE session_checkpoints
             SET label=?2, chat_summary=?3, paused_node_id=?4, updated_ms=?5
             WHERE id=?1",
            params![
                id,
                update.label,
                update.chat_summary,
                update.paused_node_id,
                now
            ],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        self.session_checkpoint(id)
    }

    pub fn delete_session_checkpoint(&mut self, id: &str) -> Result<()> {
        let children: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM session_checkpoints WHERE parent_checkpoint_id=?1",
            [id],
            |row| row.get(0),
        )?;
        if children > 0 {
            return Err(Error::Conflict(
                "checkpoint still has forked teleport children".into(),
            ));
        }
        let removed = self
            .connection
            .execute("DELETE FROM session_checkpoints WHERE id=?1", [id])?;
        if removed == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub fn checkpoint_from_run(
        &mut self,
        run_id: i64,
        label: String,
        now: i64,
    ) -> Result<CheckpointView> {
        let view = ExecutionQueue::run(self, run_id)?;
        let revision = WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?;
        let (provider_id, agent_profile_id) = infer_binding(&revision.workflow);
        let mut draft = CheckpointDraft {
            label,
            workflow_id: Some(view.workflow_id.clone()),
            workflow_revision: Some(view.revision),
            run_id: Some(run_id),
            active_node_id: view
                .steps
                .iter()
                .rev()
                .find(|step| step.state == "running" || step.state == "leased")
                .map(|step| step.node_id.clone())
                .or_else(|| view.steps.last().map(|step| step.node_id.clone())),
            paused_node_id: view
                .steps
                .iter()
                .find(|step| step.state == "ready" || step.state == "awaiting_approval")
                .map(|step| step.node_id.clone()),
            agent_profile_id,
            provider_id,
            classification: None,
            locality: None,
            permission_mode: Some(crate::permission::workflow_mode(&revision.workflow)),
            state: Some(if view.output.is_empty() {
                json!(view.input)
            } else {
                json!(view.output)
            }),
            variables: Some(json!(view.input)),
            memory_keys: Some(memory_keys_from_workflow(&revision.workflow)),
            chat_summary: view
                .input
                .get("prompt")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            parent_checkpoint_id: None,
        };
        self.resolve_checkpoint_targets(&mut draft)?;
        self.create_session_checkpoint(draft, now)
    }

    pub fn checkpoint_from_chat(
        &mut self,
        draft: ChatCheckpointDraft,
        now: i64,
    ) -> Result<CheckpointView> {
        let summary = draft
            .chat_summary
            .clone()
            .or(draft.prompt.clone())
            .unwrap_or_else(|| "Studio chat session".into());
        let mut checkpoint = CheckpointDraft {
            label: draft.label,
            workflow_id: draft.workflow_id.clone(),
            workflow_revision: None,
            run_id: None,
            active_node_id: None,
            paused_node_id: None,
            agent_profile_id: draft.agent_profile_id,
            provider_id: draft.provider_id,
            classification: None,
            locality: None,
            permission_mode: draft.permission_mode,
            state: Some(json!({
                "source": "chat",
                "session_id": draft.session_id,
                "prompt": draft.prompt,
            })),
            variables: Some(json!({})),
            memory_keys: Some(Vec::new()),
            chat_summary: Some(summary),
            parent_checkpoint_id: None,
        };
        if let Some(workflow_id) = &draft.workflow_id
            && let Ok(revision) = WorkflowStore::revision(self, workflow_id, None)
        {
            checkpoint.workflow_revision = Some(revision.revision);
            checkpoint.permission_mode = checkpoint
                .permission_mode
                .or(Some(crate::permission::workflow_mode(&revision.workflow)));
            let (provider, agent) = infer_binding(&revision.workflow);
            if checkpoint.provider_id.is_none() {
                checkpoint.provider_id = provider;
            }
            if checkpoint.agent_profile_id.is_none() {
                checkpoint.agent_profile_id = agent;
            }
            checkpoint.memory_keys = Some(memory_keys_from_workflow(&revision.workflow));
        }
        self.create_session_checkpoint(checkpoint, now)
    }

    pub fn teleport_checkpoint(
        &mut self,
        id: &str,
        request: TeleportRequest,
        now: i64,
    ) -> Result<TeleportResult> {
        let source = self.session_checkpoint(id)?;
        let mut draft = CheckpointDraft {
            label: request
                .label
                .unwrap_or_else(|| format!("{} teleport", source.label)),
            workflow_id: source.workflow_id.clone(),
            workflow_revision: source.workflow_revision,
            run_id: source.run_id,
            active_node_id: source.active_node_id.clone(),
            paused_node_id: source.paused_node_id.clone(),
            agent_profile_id: request
                .agent_profile_id
                .clone()
                .or(source.agent_profile_id.clone()),
            provider_id: request.provider_id.clone().or(source.provider_id.clone()),
            classification: request.classification.or(source.classification),
            locality: request.locality.or(source.locality),
            permission_mode: Some(source.permission_mode),
            state: Some(source.state.clone()),
            variables: Some(source.variables.clone()),
            memory_keys: Some(source.memory_keys.clone()),
            chat_summary: source.chat_summary.clone(),
            parent_checkpoint_id: Some(source.id.clone()),
        };
        if request.provider_id.is_some()
            || request.agent_profile_id.is_some()
            || request.classification.is_some()
            || request.locality.is_some()
        {
            if request.provider_id.is_some() {
                draft.provider_id = request.provider_id.clone();
            }
            if request.agent_profile_id.is_some() {
                draft.agent_profile_id = request.agent_profile_id.clone();
            }
            if request.classification.is_some() {
                draft.classification = request.classification;
            }
            if request.locality.is_some() {
                draft.locality = request.locality;
            }
        } else {
            return Err(Error::Invalid(
                "teleport requires a target provider, agent, classification, or locality".into(),
            ));
        }
        self.resolve_checkpoint_targets(&mut draft)?;
        if draft.provider_id == source.provider_id
            && draft.agent_profile_id == source.agent_profile_id
            && draft.classification == source.classification
            && draft.locality == source.locality
        {
            return Err(Error::Invalid(
                "teleport target matches the current provider and agent".into(),
            ));
        }
        let checkpoint = self.create_session_checkpoint(draft, now)?;
        let resumed_run_id = if request.resume.unwrap_or(false) {
            Some(self.resume_checkpoint(&checkpoint, now)?)
        } else {
            None
        };
        Ok(TeleportResult {
            source,
            checkpoint,
            resumed_run_id,
        })
    }

    pub fn export_checkpoint(&self, id: &str) -> Result<TeleportBundle> {
        let checkpoint = self.session_checkpoint(id)?;
        let provider = checkpoint
            .provider_id
            .as_deref()
            .and_then(|provider_id| self.model_provider(provider_id).ok())
            .map(|provider| provider_snapshot(&provider));
        let agent = checkpoint
            .agent_profile_id
            .as_deref()
            .and_then(|agent_id| self.agent_profile(agent_id).ok())
            .map(|profile| agent_snapshot(&profile));
        let bundle = TeleportBundle {
            kind: BUNDLE_KIND.into(),
            schema_version: 1,
            checkpoint,
            provider,
            agent,
        };
        if bundle_contains_secret(&bundle) {
            return Err(Error::Invalid(
                "teleport export cannot include secret material".into(),
            ));
        }
        if let Some(provider) = &bundle.provider
            && let Some(env) = &provider.api_key_env
            && !valid_env_name(env)
        {
            return Err(Error::Invalid(
                "teleport export api_key_env must be an environment variable name".into(),
            ));
        }
        Ok(bundle)
    }

    pub fn import_checkpoint(
        &mut self,
        mut bundle: TeleportBundle,
        now: i64,
    ) -> Result<CheckpointView> {
        if bundle.kind != BUNDLE_KIND || bundle.schema_version != 1 {
            return Err(Error::Invalid("unsupported teleport bundle".into()));
        }
        if bundle_contains_secret(&bundle) {
            return Err(Error::Invalid(
                "teleport import cannot include secret material".into(),
            ));
        }
        if let Some(provider) = &bundle.provider
            && let Some(env) = &provider.api_key_env
            && !valid_env_name(env)
        {
            return Err(Error::Invalid(
                "imported api_key_env must be an environment variable name".into(),
            ));
        }
        bundle.checkpoint.state = redact_value(&bundle.checkpoint.state);
        bundle.checkpoint.variables = redact_value(&bundle.checkpoint.variables);
        let draft = CheckpointDraft {
            label: bundle.checkpoint.label,
            workflow_id: bundle.checkpoint.workflow_id,
            workflow_revision: bundle.checkpoint.workflow_revision,
            run_id: None,
            active_node_id: bundle.checkpoint.active_node_id,
            paused_node_id: bundle.checkpoint.paused_node_id,
            agent_profile_id: bundle
                .checkpoint
                .agent_profile_id
                .or_else(|| bundle.agent.as_ref().map(|agent| agent.id.clone())),
            provider_id: bundle
                .checkpoint
                .provider_id
                .or_else(|| bundle.provider.as_ref().map(|provider| provider.id.clone())),
            classification: bundle.checkpoint.classification.or_else(|| {
                bundle
                    .provider
                    .as_ref()
                    .map(|provider| provider.classification)
            }),
            locality: bundle
                .checkpoint
                .locality
                .or_else(|| bundle.provider.as_ref().map(|provider| provider.locality)),
            permission_mode: Some(bundle.checkpoint.permission_mode),
            state: Some(bundle.checkpoint.state),
            variables: Some(bundle.checkpoint.variables),
            memory_keys: Some(bundle.checkpoint.memory_keys),
            chat_summary: bundle.checkpoint.chat_summary,
            parent_checkpoint_id: None,
        };
        self.create_session_checkpoint(draft, now)
    }

    pub fn execute_checkpoint_claim(
        &mut self,
        claim: &crate::model::Claim,
        now: i64,
    ) -> Result<()> {
        let binding = claim.node.checkpoint.as_ref().ok_or_else(|| {
            Error::Invalid("checkpoint nodes require a checkpoint binding".into())
        })?;
        binding.validate()?;
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run = is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        match self.apply_checkpoint_node(&workflow, &claim.node, claim, binding, now, dry_run) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, crate::ports::Failure::InvalidOutput, now),
        }
    }

    fn apply_checkpoint_node(
        &mut self,
        workflow: &Workflow,
        node: &Node,
        claim: &crate::model::Claim,
        binding: &CheckpointBinding,
        now: i64,
        dry_run: bool,
    ) -> Result<Payload> {
        let mut output = claim.input.clone();
        output.insert("checkpoint_label".into(), json!(binding.label));
        output.insert("checkpoint_action".into(), json!(binding.action.as_str()));
        if dry_run {
            output.insert("planned".into(), json!(true));
            output.insert("checkpoint_saved".into(), json!(false));
            if let Some(provider) = &binding.target_provider_id {
                output.insert("handoff_provider".into(), json!(provider));
            }
            if let Some(agent) = &binding.target_agent_id {
                output.insert("handoff_agent".into(), json!(agent));
            }
            crate::model::validate_payload(&output)?;
            return Ok(output);
        }
        let (provider_id, agent_profile_id) = infer_binding(workflow);
        // A node that checkpoints on every run would fill the instance's
        // allowance and then fail every run after that. At the limit it
        // replaces the oldest checkpoint this same node made.
        let held: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM session_checkpoints", [], |row| {
                    row.get(0)
                })?;
        if held >= MAX_CHECKPOINTS {
            let oldest: Option<String> = self
                .connection
                .query_row(
                    "SELECT c.id FROM session_checkpoints c
                     WHERE c.workflow_id=?1 AND c.active_node_id=?2 AND c.run_id IS NOT NULL
                       AND NOT EXISTS(SELECT 1 FROM session_checkpoints k WHERE k.parent_checkpoint_id=c.id)
                     ORDER BY c.created_ms, c.id LIMIT 1",
                    params![workflow.id, node.id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(oldest) = oldest {
                self.connection
                    .execute("DELETE FROM session_checkpoints WHERE id=?1", [&oldest])?;
                output.insert("checkpoint_replaced".into(), json!(oldest));
            }
        }
        // What the run carries is stored as it can be stored: a long prompt
        // is cut and a text that reads as a credential is redacted. Either
        // used to fail the step.
        let carried = redact_value(&json!(claim.input));
        let created = self.create_session_checkpoint(
            CheckpointDraft {
                label: binding.label.clone(),
                workflow_id: Some(workflow.id.clone()),
                workflow_revision: None,
                run_id: Some(claim.run_id),
                active_node_id: Some(node.id.clone()),
                paused_node_id: Some(node.id.clone()),
                agent_profile_id,
                provider_id,
                classification: None,
                locality: None,
                permission_mode: Some(crate::permission::effective_mode(workflow, node)),
                state: Some(carried.clone()),
                variables: Some(carried),
                memory_keys: binding.memory_keys.clone(),
                chat_summary: claim
                    .input
                    .get("prompt")
                    .and_then(Value::as_str)
                    .and_then(node_summary),
                parent_checkpoint_id: None,
            },
            now,
        )?;
        output.insert("checkpoint_id".into(), json!(created.id));
        output.insert("checkpoint_saved".into(), json!(true));
        if binding.action == CheckpointAction::Handoff {
            let teleported = self.teleport_checkpoint(
                &created.id,
                TeleportRequest {
                    provider_id: binding.target_provider_id.clone(),
                    agent_profile_id: binding.target_agent_id.clone(),
                    classification: binding.target_classification,
                    locality: binding.target_locality,
                    label: Some(format!("{} handoff", binding.label)),
                    resume: Some(false),
                },
                now,
            )?;
            output.insert("teleport_id".into(), json!(teleported.checkpoint.id));
            if let Some(provider) = teleported.checkpoint.provider_id {
                output.insert("handoff_provider".into(), json!(provider));
            }
            if let Some(agent) = teleported.checkpoint.agent_profile_id {
                output.insert("handoff_agent".into(), json!(agent));
            }
        }
        crate::model::validate_payload(&output)?;
        Ok(output)
    }

    fn resume_checkpoint(&mut self, checkpoint: &CheckpointView, now: i64) -> Result<i64> {
        let workflow_id = checkpoint
            .workflow_id
            .clone()
            .ok_or_else(|| Error::Invalid("checkpoint has no workflow to resume".into()))?;
        let mut input = payload_from_state(&checkpoint.state);
        input.insert("checkpoint_id".into(), json!(checkpoint.id));
        if let Some(provider) = &checkpoint.provider_id {
            input.insert("teleport_provider".into(), json!(provider));
        }
        if let Some(agent) = &checkpoint.agent_profile_id {
            input.insert("teleport_agent".into(), json!(agent));
        }
        crate::model::validate_payload(&input)?;
        Ok(self
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id,
                    input,
                    idempotency_key: None,
                    revision: checkpoint.workflow_revision,
                },
                now,
            )?
            .run_id)
    }

    fn resolve_checkpoint_targets(&self, draft: &mut CheckpointDraft) -> Result<()> {
        if let Some(agent_id) = &draft.agent_profile_id {
            let profile = self.agent_profile(agent_id)?;
            if !profile.enabled {
                return Err(Error::Invalid("target agent profile is disabled".into()));
            }
            if draft.provider_id.is_none() {
                draft.provider_id = profile.provider_id.clone();
            }
            if draft.permission_mode.is_none() {
                draft.permission_mode = Some(profile.permission_mode);
            }
        }
        if draft.provider_id.is_none()
            && (draft.classification.is_some() || draft.locality.is_some())
        {
            let matched = self.list_model_providers()?.into_iter().find(|provider| {
                provider.enabled
                    && draft
                        .classification
                        .is_none_or(|class| provider.classification == class)
                    && draft
                        .locality
                        .is_none_or(|locality| provider.locality == locality)
            });
            draft.provider_id = matched.map(|provider| provider.id);
        }
        if let Some(provider_id) = &draft.provider_id {
            let provider = self.model_provider(provider_id)?;
            if !provider.enabled {
                return Err(Error::Invalid("target provider is disabled".into()));
            }
            draft.classification = Some(provider.classification);
            draft.locality = Some(provider.locality);
        }
        Ok(())
    }
}

fn memory_keys_from_workflow(workflow: &Workflow) -> Vec<String> {
    workflow
        .nodes
        .iter()
        .filter_map(|node| node.memory.as_ref())
        .filter_map(|binding| {
            binding
                .key
                .as_ref()
                .map(|key| format!("{}:{}:{key}", binding.scope(), binding.namespace))
        })
        .take(MAX_KEYS)
        .collect()
}

pub fn preview_checkpoint(node: &Node, mut input: Payload) -> Result<Payload> {
    if let Some(binding) = &node.checkpoint {
        input.insert("checkpoint_label".into(), json!(binding.label));
        input.insert("checkpoint_action".into(), json!(binding.action.as_str()));
        input.insert("checkpoint_saved".into(), json!(false));
        if let Some(provider) = &binding.target_provider_id {
            input.insert("handoff_provider".into(), json!(provider));
        }
        if let Some(agent) = &binding.target_agent_id {
            input.insert("handoff_agent".into(), json!(agent));
        }
    }
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_bindings_require_handoff_targets() {
        let save = CheckpointBinding {
            label: "mid-session".into(),
            action: CheckpointAction::Save,
            target_provider_id: None,
            target_agent_id: None,
            target_classification: None,
            target_locality: None,
            memory_keys: None,
        };
        save.validate().unwrap();
        let mut handoff = save.clone();
        handoff.action = CheckpointAction::Handoff;
        assert!(handoff.validate().is_err());
        handoff.target_classification = Some(Classification::Abliterated);
        handoff.validate().unwrap();
    }

    #[test]
    fn a_run_prompt_becomes_a_summary_that_can_be_stored() {
        let long = format!(
            "{}\r\nsend Bearer abcdefghijklmnopqrstuvwxyz012345 {}",
            "é".repeat(3_000),
            "x".repeat(3_000)
        );
        let summary = node_summary(&long).expect("a summary");
        assert!(summary.len() <= MAX_SUMMARY);
        assert!(summary.starts_with("ééé"));
        assert!(!summary.contains('\r'));
        assert!(!summary.contains("abcdefghijklmnopqrstuvwxyz012345"));
        assert!(valid_text(&summary, MAX_SUMMARY, true));
        assert!(!contains_secret_material(&summary));
        assert_eq!(node_summary("  \u{7} "), None);
        assert_eq!(node_summary("plain").as_deref(), Some("plain"));
    }
}
