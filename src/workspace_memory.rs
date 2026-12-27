//! Persistent SQLite workspace memory with secret redaction and search.
use crate::model::{Error, Result, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use crate::workflow_nodes::{
    MemoryBinding, MemoryOp, redact_value, reject_secret_value, valid_memory_token,
};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_ENTRIES: i64 = 2_048;
pub const MAX_VALUE_BYTES: usize = 16_384;
const MAX_PAGE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryDraft {
    pub namespace: String,
    pub key: String,
    pub value: Value,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_scope")]
    pub scope: String,
}

fn default_scope() -> String {
    "workspace".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryUpdate {
    pub value: Value,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_scope")]
    pub scope: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryQuery {
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MemoryEntry {
    pub id: String,
    pub namespace: String,
    pub key: String,
    pub value: Value,
    pub tags: Vec<String>,
    pub scope: String,
    pub updated_at: i64,
}

impl MemoryDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_memory_token(&self.namespace, 64) || !valid_memory_token(&self.key, 64) {
            return Err(Error::Invalid("invalid memory namespace or key".into()));
        }
        if !valid_memory_token(&self.scope, 64) {
            return Err(Error::Invalid("invalid memory scope".into()));
        }
        if self.tags.len() > 16 || self.tags.iter().any(|tag| !valid_memory_token(tag, 32)) {
            return Err(Error::Invalid("invalid memory tags".into()));
        }
        reject_secret_value(&self.value)?;
        let encoded = serde_json::to_vec(&self.value)
            .map_err(|_| Error::Invalid("invalid memory value".into()))?;
        if encoded.len() > MAX_VALUE_BYTES {
            return Err(Error::Invalid("memory value exceeds 16 KiB".into()));
        }
        Ok(())
    }
}

fn row_entry(row: &Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let raw: String = row.get(3)?;
    let value: Value = serde_json::from_str(&raw).unwrap_or(Value::String(raw));
    let tags: Vec<String> = serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default();
    Ok(MemoryEntry {
        id: row.get(0)?,
        namespace: row.get(1)?,
        key: row.get(2)?,
        value: redact_value(&value),
        tags,
        scope: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn memory_id_in(workspace_id: &str, namespace: &str, key: &str, scope: &str) -> String {
    crate::studio_workspaces::memory_entry_id(workspace_id, namespace, key, scope)
}

fn query_workspace(query: &MemoryQuery) -> crate::model::Result<String> {
    crate::studio_workspaces::resolve_workspace_id(query.workspace_id.as_deref())
}

impl SqliteStore {
    pub fn list_workspace_memory(&self, query: &MemoryQuery) -> Result<Vec<MemoryEntry>> {
        let workspace_id = query_workspace(query)?;
        self.require_workspace(&workspace_id)?;
        let limit = query.limit.unwrap_or(50).clamp(1, MAX_PAGE);
        let mut statement = self.connection.prepare(
            "SELECT id, namespace, key, value, tags, scope, updated_ms
             FROM workspace_memory
             WHERE COALESCE(workspace_id, 'default')=?1
             ORDER BY updated_ms DESC, id",
        )?;
        let rows = statement.query_map([&workspace_id], row_entry)?;
        let mut entries = Vec::new();
        for row in rows {
            let entry = row?;
            if matches_query(&entry, query) {
                entries.push(entry);
            }
            if entries.len() as u32 >= limit {
                break;
            }
        }
        Ok(entries)
    }

    pub fn workspace_memory(&self, id: &str) -> Result<MemoryEntry> {
        self.connection
            .query_row(
                "SELECT id, namespace, key, value, tags, scope, updated_ms
                 FROM workspace_memory WHERE id=?1",
                [id],
                row_entry,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn upsert_workspace_memory(&mut self, draft: MemoryDraft, now: i64) -> Result<MemoryEntry> {
        self.upsert_workspace_memory_in(draft, crate::studio_workspaces::DEFAULT_WORKSPACE, now)
    }

    pub fn upsert_workspace_memory_in(
        &mut self,
        draft: MemoryDraft,
        workspace_id: &str,
        now: i64,
    ) -> Result<MemoryEntry> {
        draft.validate()?;
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let id = memory_id_in(&workspace_id, &draft.namespace, &draft.key, &draft.scope);
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM workspace_memory", [], |row| {
                    row.get(0)
                })?;
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspace_memory WHERE id=?1)",
            [&id],
            |row| row.get(0),
        )?;
        if !exists && count >= MAX_ENTRIES {
            return Err(Error::Capacity);
        }
        let value = serde_json::to_string(&draft.value)
            .map_err(|_| Error::Invalid("invalid memory value".into()))?;
        let tags = serde_json::to_string(&draft.tags)
            .map_err(|_| Error::Invalid("invalid memory tags".into()))?;
        self.connection.execute(
            "INSERT INTO workspace_memory(id, namespace, key, value, tags, scope, updated_ms, workspace_id)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(id) DO UPDATE SET
                value=excluded.value, tags=excluded.tags, updated_ms=excluded.updated_ms",
            params![
                id,
                draft.namespace,
                draft.key,
                value,
                tags,
                draft.scope,
                now,
                workspace_id
            ],
        )?;
        self.workspace_memory(&id)
    }

    pub fn update_workspace_memory(
        &mut self,
        id: &str,
        update: MemoryUpdate,
        now: i64,
    ) -> Result<MemoryEntry> {
        // The entry is changed where it stands: its workspace and its scope
        // are part of its id, so neither is taken from the request.
        let current = self.workspace_memory(id)?;
        let draft = MemoryDraft {
            namespace: current.namespace,
            key: current.key,
            value: update.value,
            tags: update.tags,
            scope: current.scope,
        };
        draft.validate()?;
        let value = serde_json::to_string(&draft.value)
            .map_err(|_| Error::Invalid("invalid memory value".into()))?;
        let tags = serde_json::to_string(&draft.tags)
            .map_err(|_| Error::Invalid("invalid memory tags".into()))?;
        self.connection.execute(
            "UPDATE workspace_memory SET value=?2, tags=?3, updated_ms=?4 WHERE id=?1",
            params![id, value, tags, now],
        )?;
        self.workspace_memory(id)
    }

    pub fn delete_workspace_memory(&mut self, id: &str) -> Result<()> {
        let removed = self
            .connection
            .execute("DELETE FROM workspace_memory WHERE id=?1", [id])?;
        if removed == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub fn apply_memory_node(
        &mut self,
        binding: &MemoryBinding,
        input: crate::model::Payload,
        now: i64,
        dry_run: bool,
    ) -> Result<crate::model::Payload> {
        self.apply_memory_node_in(
            binding,
            input,
            now,
            dry_run,
            crate::studio_workspaces::DEFAULT_WORKSPACE,
        )
    }

    pub fn apply_memory_node_in(
        &mut self,
        binding: &MemoryBinding,
        mut input: crate::model::Payload,
        now: i64,
        dry_run: bool,
        workspace_id: &str,
    ) -> Result<crate::model::Payload> {
        binding.validate()?;
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(Some(workspace_id))?;
        input.insert("memory_operation".into(), json!(binding.operation.as_str()));
        input.insert("memory_namespace".into(), json!(binding.namespace));
        input.insert("memory_scope".into(), json!(binding.scope()));
        if dry_run {
            input.insert("planned".into(), json!(true));
            match binding.operation {
                MemoryOp::Read | MemoryOp::Delete => {
                    if let Some(key) = &binding.key {
                        input.insert("memory_key".into(), json!(key));
                        if let Ok(entry) = self.lookup_memory_in(binding, key, &workspace_id) {
                            input.insert("memory_value".into(), entry.value);
                            input.insert("memory_found".into(), json!(true));
                        } else {
                            input.insert("memory_found".into(), json!(false));
                        }
                    }
                }
                MemoryOp::Write => {
                    if let Some(key) = &binding.key {
                        input.insert("memory_key".into(), json!(key));
                    }
                    input.insert(
                        "memory_preview".into(),
                        preview_write_value(binding, &input)?,
                    );
                }
                MemoryOp::Search => {
                    let hits = self.list_workspace_memory(&MemoryQuery {
                        namespace: Some(binding.namespace.clone()),
                        query: binding.query.clone(),
                        tags: binding.tags.clone(),
                        scope: Some(binding.scope().into()),
                        limit: Some(16),
                        key: binding.key.clone(),
                        workspace_id: Some(workspace_id.clone()),
                    })?;
                    input.insert("memory_hits".into(), json!(hits));
                }
            }
            crate::model::validate_payload(&input)?;
            return Ok(input);
        }
        match binding.operation {
            MemoryOp::Read => {
                let key = binding.key.as_deref().unwrap();
                input.insert("memory_key".into(), json!(key));
                match self.lookup_memory_in(binding, key, &workspace_id) {
                    Ok(entry) => {
                        input.insert("memory_value".into(), entry.value);
                        input.insert("memory_found".into(), json!(true));
                        input.insert("memory_id".into(), json!(entry.id));
                    }
                    Err(Error::NotFound) => {
                        input.insert("memory_found".into(), json!(false));
                    }
                    Err(error) => return Err(error),
                }
            }
            MemoryOp::Write => {
                let key = binding.key.clone().unwrap();
                let value = preview_write_value(binding, &input)?;
                let entry = self.upsert_workspace_memory_in(
                    MemoryDraft {
                        namespace: binding.namespace.clone(),
                        key: key.clone(),
                        value,
                        tags: binding.tags.clone().unwrap_or_default(),
                        scope: binding.scope().into(),
                    },
                    &workspace_id,
                    now,
                )?;
                input.insert("memory_key".into(), json!(key));
                input.insert("memory_id".into(), json!(entry.id));
                input.insert("memory_value".into(), entry.value);
                input.insert("memory_written".into(), json!(true));
            }
            MemoryOp::Search => {
                let hits = self.list_workspace_memory(&MemoryQuery {
                    namespace: Some(binding.namespace.clone()),
                    query: binding.query.clone(),
                    tags: binding.tags.clone(),
                    scope: Some(binding.scope().into()),
                    limit: Some(16),
                    key: binding.key.clone(),
                    workspace_id: Some(workspace_id.clone()),
                })?;
                input.insert("memory_hits".into(), json!(hits));
            }
            MemoryOp::Delete => {
                let key = binding.key.as_deref().unwrap();
                let id = memory_id_in(&workspace_id, &binding.namespace, key, binding.scope());
                let existed = self.workspace_memory(&id).is_ok();
                if existed {
                    self.delete_workspace_memory(&id)?;
                }
                input.insert("memory_key".into(), json!(key));
                input.insert("memory_deleted".into(), json!(existed));
            }
        }
        crate::model::validate_payload(&input)?;
        Ok(input)
    }

    fn lookup_memory_in(
        &self,
        binding: &MemoryBinding,
        key: &str,
        workspace_id: &str,
    ) -> Result<MemoryEntry> {
        let id = memory_id_in(workspace_id, &binding.namespace, key, binding.scope());
        self.workspace_memory(&id)
    }
}

fn preview_write_value(binding: &MemoryBinding, input: &crate::model::Payload) -> Result<Value> {
    let value = if let Some(value) = &binding.value {
        value.clone()
    } else if let Some(path) = &binding.value_path {
        crate::model::payload_at_path(input, path)
            .cloned()
            .ok_or_else(|| Error::Invalid("memory value path is missing from the input".into()))?
    } else {
        return Err(Error::Invalid("memory write is missing a value".into()));
    };
    reject_secret_value(&value)?;
    Ok(redact_value(&value))
}

fn matches_query(entry: &MemoryEntry, query: &MemoryQuery) -> bool {
    if query
        .namespace
        .as_deref()
        .is_some_and(|namespace| entry.namespace != namespace)
    {
        return false;
    }
    if query.key.as_deref().is_some_and(|key| entry.key != key) {
        return false;
    }
    if query
        .scope
        .as_deref()
        .is_some_and(|scope| entry.scope != scope)
    {
        return false;
    }
    if let Some(tags) = &query.tags
        && tags
            .iter()
            .any(|tag| !entry.tags.iter().any(|item| item == tag))
    {
        return false;
    }
    if let Some(text) = query.query.as_deref().filter(|text| !text.is_empty()) {
        if contains_secret_material(text) || !valid_text(text, 256, false) {
            return false;
        }
        let haystack = format!(
            "{} {} {} {} {}",
            entry.id,
            entry.namespace,
            entry.key,
            entry.tags.join(" "),
            entry.value
        )
        .to_ascii_lowercase();
        if !haystack.contains(&text.to_ascii_lowercase()) {
            return false;
        }
    }
    true
}
