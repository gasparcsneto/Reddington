//! Isolated Side Chat threads that never write into the main workflow run.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{ModelProvider, contains_secret_material};
use crate::sqlite::SqliteStore;
use crate::workflow_nodes::redact_value;
use crate::workspace_memory::MemoryDraft;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_THREADS: i64 = 256;
pub const MAX_MESSAGES: i64 = 512;
const MAX_TITLE: usize = 120;
const MAX_CONTENT: usize = 8_192;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideChatThreadDraft {
    pub title: String,
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideChatThreadUpdate {
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideChatQuery {
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideChatMessageDraft {
    pub content: String,
    #[serde(default = "default_role")]
    pub role: String,
    /// The model that answers. Without one: the workspace's default
    /// provider, then the first enabled provider that can be called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

/// What answering a side chat message needs. It is read under the store's
/// lock; the model is called outside it.
#[derive(Clone, Debug)]
pub struct SideChatAsk {
    /// Asked in this order until one answers.
    pub providers: Vec<ModelProvider>,
    pub system_prompt: String,
    pub prompt: String,
}

/// How much of the thread the model is shown.
const HISTORY_MESSAGES: usize = 12;
const MAX_REPLY: usize = 8_000;
/// How many providers one message may be tried on.
const MAX_CANDIDATES: usize = 3;

fn default_role() -> String {
    "user".into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromoteTarget {
    Memory,
    Main,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideChatPromote {
    pub target: PromoteTarget,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SideChatThread {
    pub id: String,
    pub title: String,
    pub workflow_id: Option<String>,
    pub session_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SideChatMessage {
    pub id: String,
    pub thread_id: String,
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SideChatTurn {
    pub thread: SideChatThread,
    pub user: SideChatMessage,
    pub assistant: SideChatMessage,
    /// The model provider that wrote the answer.
    pub provider_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SideChatPromotion {
    pub thread_id: String,
    pub target: PromoteTarget,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
}

impl SideChatThreadDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.title, MAX_TITLE, false) || contains_secret_material(&self.title) {
            return Err(Error::Invalid("invalid side chat title".into()));
        }
        if let Some(id) = &self.workflow_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid side chat workflow id".into()));
        }
        if let Some(id) = &self.session_id
            && !valid_id(id)
        {
            return Err(Error::Invalid("invalid side chat session id".into()));
        }
        Ok(())
    }
}

fn row_thread(row: &Row<'_>) -> rusqlite::Result<SideChatThread> {
    Ok(SideChatThread {
        id: row.get(0)?,
        workflow_id: row.get(1)?,
        session_id: row.get(2)?,
        title: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

fn row_message(row: &Row<'_>) -> rusqlite::Result<SideChatMessage> {
    Ok(SideChatMessage {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        role: row.get(2)?,
        content: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn new_id(store: &SqliteStore, prefix: &str) -> Result<String> {
    let token: String =
        store
            .connection
            .query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
    Ok(format!("{prefix}-{token}"))
}

fn check_message(draft: &SideChatMessageDraft) -> Result<()> {
    if draft.role != "user" {
        return Err(Error::Invalid(
            "side chat posts accept user messages only".into(),
        ));
    }
    if !valid_text(&draft.content, MAX_CONTENT, true) || contains_secret_material(&draft.content) {
        return Err(Error::Invalid("invalid side chat message".into()));
    }
    if let Some(id) = &draft.provider_id
        && !valid_id(id)
    {
        return Err(Error::Invalid("invalid side chat provider id".into()));
    }
    Ok(())
}

fn callable(provider: &ModelProvider) -> bool {
    provider.enabled && crate::agent_profiles::can_dispatch(provider)
}

impl SqliteStore {
    pub fn list_side_chat_threads(&self, query: &SideChatQuery) -> Result<Vec<SideChatThread>> {
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(query.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(
            "SELECT id, workflow_id, session_id, title, created_ms, updated_ms
             FROM side_chat_threads
             WHERE COALESCE(workspace_id, 'default')=?1
             ORDER BY updated_ms DESC, id",
        )?;
        let rows = statement.query_map([&workspace_id], row_thread)?;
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
            if let Some(session_id) = &query.session_id
                && item.session_id.as_deref() != Some(session_id)
            {
                continue;
            }
            if let Some(needle) = &needle
                && !item.title.to_ascii_lowercase().contains(needle)
                && !item.id.to_ascii_lowercase().contains(needle)
            {
                continue;
            }
            items.push(item);
        }
        Ok(items)
    }

    pub fn side_chat_thread(&self, id: &str) -> Result<SideChatThread> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid side chat thread id".into()));
        }
        self.connection
            .query_row(
                "SELECT id, workflow_id, session_id, title, created_ms, updated_ms
                 FROM side_chat_threads WHERE id=?1",
                [id],
                row_thread,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn side_chat_workspace_id(&self, id: &str) -> Result<String> {
        let workspace_id = self
            .connection
            .query_row(
                "SELECT workspace_id FROM side_chat_threads WHERE id=?1",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        crate::studio_workspaces::resolve_workspace_id(workspace_id.as_deref())
    }

    pub fn create_side_chat_thread(
        &mut self,
        draft: SideChatThreadDraft,
        now: i64,
    ) -> Result<SideChatThread> {
        draft.validate()?;
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM side_chat_threads", [], |row| {
                    row.get(0)
                })?;
        if count >= MAX_THREADS {
            return Err(Error::Capacity);
        }
        let id = new_id(self, "side")?;
        let workspace_id = if let Some(workflow_id) = &draft.workflow_id {
            self.workflow_workspace_id(workflow_id)
                .unwrap_or_else(|_| crate::studio_workspaces::DEFAULT_WORKSPACE.into())
        } else {
            crate::studio_workspaces::DEFAULT_WORKSPACE.into()
        };
        self.connection.execute(
            "INSERT INTO side_chat_threads(id,workflow_id,session_id,title,created_ms,updated_ms,workspace_id)
             VALUES(?1,?2,?3,?4,?5,?5,?6)",
            params![
                id,
                draft.workflow_id,
                draft.session_id,
                draft.title,
                now,
                workspace_id
            ],
        )?;
        self.side_chat_thread(&id)
    }

    pub fn update_side_chat_thread(
        &mut self,
        id: &str,
        update: SideChatThreadUpdate,
        now: i64,
    ) -> Result<SideChatThread> {
        if !valid_text(&update.title, MAX_TITLE, false) || contains_secret_material(&update.title) {
            return Err(Error::Invalid("invalid side chat title".into()));
        }
        let changed = self.connection.execute(
            "UPDATE side_chat_threads SET title=?2, updated_ms=?3 WHERE id=?1",
            params![id, update.title, now],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        self.side_chat_thread(id)
    }

    pub fn delete_side_chat_thread(&mut self, id: &str) -> Result<()> {
        self.side_chat_thread(id)?;
        self.connection
            .execute("DELETE FROM side_chat_messages WHERE thread_id=?1", [id])?;
        self.connection
            .execute("DELETE FROM side_chat_threads WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn list_side_chat_messages(&self, thread_id: &str) -> Result<Vec<SideChatMessage>> {
        self.side_chat_thread(thread_id)?;
        let mut statement = self.connection.prepare(
            "SELECT id, thread_id, role, content, created_ms
             FROM side_chat_messages WHERE thread_id=?1 ORDER BY created_ms, id",
        )?;
        let rows = statement.query_map([thread_id], row_message)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn side_chat_room(&self, thread_id: &str) -> Result<()> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM side_chat_messages WHERE thread_id=?1",
            [thread_id],
            |row| row.get(0),
        )?;
        if count + 2 > MAX_MESSAGES {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    /// The models that may answer this thread, in the order they are asked:
    /// the one named in the message and no other; else the workspace's
    /// default, then the providers people registered, then the built-in
    /// ones (which are listed whether or not anything runs behind them).
    /// With none, the message is refused: the side chat used to answer with
    /// a fixed sentence that no model had written.
    fn side_chat_providers(
        &self,
        thread_id: &str,
        wanted: Option<&str>,
    ) -> Result<Vec<ModelProvider>> {
        if let Some(id) = wanted {
            let provider = self.model_provider(id)?;
            if !callable(&provider) {
                return Err(Error::Conflict(format!(
                    "the provider {id} cannot answer a side chat: it is disabled, an ACP harness or has no address"
                )));
            }
            return Ok(vec![provider]);
        }
        let workspace = self.side_chat_workspace_id(thread_id)?;
        let preferred = self
            .studio_workspace(&workspace)
            .ok()
            .and_then(|view| view.default_provider_id);
        let mut providers: Vec<ModelProvider> = self
            .list_model_providers()?
            .into_iter()
            .filter(callable)
            .collect();
        providers.sort_by_key(|provider| {
            (
                preferred.as_deref() != Some(provider.id.as_str()),
                provider.builtin,
            )
        });
        providers.truncate(MAX_CANDIDATES);
        if providers.is_empty() {
            return Err(Error::Conflict(
                "no model provider can answer the side chat: register and enable one under Models, or set the workspace's default provider".into(),
            ));
        }
        Ok(providers)
    }

    /// Checks the message and gathers what the model is asked. Writes nothing.
    pub fn prepare_side_chat_reply(
        &self,
        thread_id: &str,
        draft: &SideChatMessageDraft,
    ) -> Result<SideChatAsk> {
        let thread = self.side_chat_thread(thread_id)?;
        check_message(draft)?;
        self.side_chat_room(thread_id)?;
        let providers = self.side_chat_providers(thread_id, draft.provider_id.as_deref())?;
        let history = self.list_side_chat_messages(thread_id)?;
        let mut prompt = String::new();
        let skip = history.len().saturating_sub(HISTORY_MESSAGES);
        for message in history.iter().skip(skip) {
            let who = if message.role == "user" {
                "User"
            } else {
                "Assistant"
            };
            prompt.push_str(&format!("{who}: {}\n\n", message.content));
        }
        prompt.push_str(&format!("User: {}", draft.content));
        let about = match &thread.workflow_id {
            Some(id) => format!(" The question is asked beside the workflow `{id}`."),
            None => String::new(),
        };
        Ok(SideChatAsk {
            providers,
            system_prompt: format!(
                "You answer a side question in a thread titled \"{}\".{about} Nothing you say changes a workflow or a run. Answer the last user message directly.",
                thread.title
            ),
            prompt,
        })
    }

    /// Stores the question and the answer a model gave to it.
    pub fn post_side_chat_message(
        &mut self,
        thread_id: &str,
        draft: SideChatMessageDraft,
        reply: &str,
        provider_id: &str,
        now: i64,
    ) -> Result<SideChatTurn> {
        self.side_chat_thread(thread_id)?;
        check_message(&draft)?;
        self.side_chat_room(thread_id)?;
        let reply = crate::workflow_resilience::redact_reply(reply, MAX_REPLY);
        if reply.is_empty() {
            return Err(Error::Conflict(format!(
                "the provider {provider_id} answered the side chat with nothing"
            )));
        }
        let user = self.insert_side_chat_message(thread_id, "user", &draft.content, now)?;
        // One millisecond later, so the pair reads back in order.
        let assistant = self.insert_side_chat_message(thread_id, "assistant", &reply, now + 1)?;
        self.connection.execute(
            "UPDATE side_chat_threads SET updated_ms=?2 WHERE id=?1",
            params![thread_id, now + 1],
        )?;
        Ok(SideChatTurn {
            thread: self.side_chat_thread(thread_id)?,
            user,
            assistant,
            provider_id: provider_id.to_owned(),
        })
    }

    pub fn promote_side_chat(
        &mut self,
        thread_id: &str,
        request: SideChatPromote,
        now: i64,
    ) -> Result<SideChatPromotion> {
        let thread = self.side_chat_thread(thread_id)?;
        let messages = self.list_side_chat_messages(thread_id)?;
        let content = if let Some(message_id) = &request.message_id {
            messages
                .iter()
                .find(|message| message.id == *message_id)
                .map(|message| message.content.clone())
                .ok_or(Error::NotFound)?
        } else {
            messages
                .iter()
                .rev()
                .find(|message| message.role == "assistant" || message.role == "user")
                .map(|message| message.content.clone())
                .ok_or_else(|| Error::Invalid("side chat has no messages to promote".into()))?
        };
        if contains_secret_material(&content) {
            return Err(Error::Invalid(
                "promoted side chat content cannot include secret material".into(),
            ));
        }
        match request.target {
            PromoteTarget::Memory => {
                let namespace = request.namespace.unwrap_or_else(|| "sidechat".into());
                let key = request.key.unwrap_or_else(|| thread.id.replace('-', "_"));
                let workspace_id = self.side_chat_workspace_id(thread_id)?;
                let entry = self.upsert_workspace_memory_in(
                    MemoryDraft {
                        namespace,
                        key,
                        value: redact_value(&Value::String(content.clone())),
                        tags: vec!["sidechat".into(), "promoted".into()],
                        scope: "workspace".into(),
                    },
                    &workspace_id,
                    now,
                )?;
                Ok(SideChatPromotion {
                    thread_id: thread.id,
                    target: PromoteTarget::Memory,
                    content,
                    memory_id: Some(entry.id),
                })
            }
            PromoteTarget::Main => Ok(SideChatPromotion {
                thread_id: thread.id,
                target: PromoteTarget::Main,
                content,
                memory_id: None,
            }),
        }
    }

    fn insert_side_chat_message(
        &mut self,
        thread_id: &str,
        role: &str,
        content: &str,
        now: i64,
    ) -> Result<SideChatMessage> {
        let id = new_id(self, "msg")?;
        self.connection.execute(
            "INSERT INTO side_chat_messages(id,thread_id,role,content,created_ms)
             VALUES(?1,?2,?3,?4,?5)",
            params![id, thread_id, role, content, now],
        )?;
        self.connection
            .query_row(
                "SELECT id, thread_id, role, content, created_ms FROM side_chat_messages WHERE id=?1",
                [&id],
                row_message,
            )
            .map_err(Into::into)
    }
}
