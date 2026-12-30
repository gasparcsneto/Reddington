//! Private editable documents. Saving a draft never records a workflow revision.
use crate::model::{Error, MAX_JSON_REVISION, Result, Workflow, valid_id};
use crate::sqlite::SqliteStore;
use crate::workflow_resilience::reject_secrets;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_DRAFTS: u32 = 32;
const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
pub const BODY_LIMIT: usize = MAX_DOCUMENT_BYTES + 1024;

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_drafts (
             workspace_id TEXT NOT NULL REFERENCES studio_workspaces(id) ON DELETE CASCADE,
             actor_id TEXT NOT NULL,
             workflow_id TEXT NOT NULL,
             base_revision INTEGER,
             generation INTEGER NOT NULL CHECK(generation>0 AND generation<=9007199254740991),
             updated_ms INTEGER NOT NULL,
             document TEXT NOT NULL,
             PRIMARY KEY(workspace_id,actor_id,workflow_id)
         )",
    )?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftUpdate {
    pub base_revision: Option<i64>,
    pub expected_generation: Option<i64>,
    pub document: Value,
}

#[derive(Serialize)]
pub struct DraftSummary {
    pub workflow_id: String,
    pub base_revision: Option<i64>,
    pub generation: i64,
    pub updated_ms: i64,
    pub name: String,
}

#[derive(Serialize)]
pub struct WorkflowDraft {
    #[serde(flatten)]
    pub summary: DraftSummary,
    pub document: Value,
}

#[derive(Serialize)]
pub struct DraftRestore {
    #[serde(flatten)]
    pub draft: WorkflowDraft,
    pub current_revision: Option<i64>,
    pub saved_document: Option<Workflow>,
}

fn scope(workspace: &str, actor: &str, workflow: &str) -> Result<()> {
    let actor_valid = actor == "local-operator" || actor.strip_prefix('@').is_some_and(valid_id);
    if !valid_id(workspace) || !actor_valid || !valid_id(workflow) {
        return Err(Error::Invalid("invalid workflow draft scope".into()));
    }
    Ok(())
}

fn read(db: &Connection, workspace: &str, actor: &str, workflow: &str) -> Result<WorkflowDraft> {
    let (base_revision, generation, updated_ms, text) = db
        .query_row(
            "SELECT d.base_revision,d.generation,d.updated_ms,d.document
             FROM workflow_drafts d LEFT JOIN workflows w ON w.id=d.workflow_id
             WHERE d.workspace_id=?1 AND d.actor_id=?2 AND d.workflow_id=?3
               AND (w.id IS NULL OR COALESCE(w.workspace_id,'default')=?1)",
            params![workspace, actor, workflow],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    let document: Value = crate::sqlite::decode(&text)?;
    let name = document["name"]
        .as_str()
        .ok_or_else(|| Error::Storage("invalid draft name in storage".into()))?;
    Ok(WorkflowDraft {
        summary: DraftSummary {
            workflow_id: workflow.into(),
            base_revision,
            generation,
            updated_ms,
            name: name.into(),
        },
        document,
    })
}

impl SqliteStore {
    pub fn workflow_drafts(&self, workspace: &str, actor: &str) -> Result<Vec<DraftSummary>> {
        scope(workspace, actor, "list")?;
        self.require_workspace(workspace)?;
        let mut statement = self.connection.prepare(
            "SELECT d.workflow_id,d.base_revision,d.generation,d.updated_ms,json_extract(d.document,'$.name')
             FROM workflow_drafts d LEFT JOIN workflows w ON w.id=d.workflow_id
             WHERE d.workspace_id=?1 AND d.actor_id=?2
               AND (w.id IS NULL OR COALESCE(w.workspace_id,'default')=?1)
             ORDER BY d.updated_ms DESC,d.workflow_id LIMIT ?3",
        )?;
        let rows = statement.query_map(params![workspace, actor, MAX_DRAFTS], |row| {
            Ok(DraftSummary {
                workflow_id: row.get(0)?,
                base_revision: row.get(1)?,
                generation: row.get(2)?,
                updated_ms: row.get(3)?,
                name: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn workflow_draft(
        &mut self,
        workspace: &str,
        actor: &str,
        workflow: &str,
    ) -> Result<DraftRestore> {
        scope(workspace, actor, workflow)?;
        let tx = self.connection.transaction()?;
        let draft = read(&tx, workspace, actor, workflow)?;
        let saved = match crate::sqlite::revision(&tx, workflow, None) {
            Ok(revision) => Some(revision),
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        let current_revision = saved.as_ref().map(|revision| revision.revision);
        let saved_document = saved
            .filter(|revision| Some(revision.revision) == draft.summary.base_revision)
            .map(|revision| revision.workflow);
        tx.commit()?;
        Ok(DraftRestore {
            draft,
            current_revision,
            saved_document,
        })
    }

    pub fn save_workflow_draft(
        &mut self,
        workspace: &str,
        actor: &str,
        workflow: &str,
        update: DraftUpdate,
        now: i64,
    ) -> Result<DraftSummary> {
        scope(workspace, actor, workflow)?;
        reject_secrets(&update.document)?;
        let text = crate::sqlite::encode(&update.document)?;
        if text.len() > MAX_DOCUMENT_BYTES {
            return Err(Error::Invalid("workflow draft exceeds 256 KiB".into()));
        }
        // Editing may leave disconnected nodes. Require the document's typed
        // structure, but leave executable graph validation to explicit save.
        let parsed: Workflow = crate::sqlite::decode(&text)
            .map_err(|_| Error::Invalid("workflow draft is not a workflow document".into()))?;
        if parsed.id != workflow || parsed.name.trim().is_empty() || parsed.name.len() > 256 {
            return Err(Error::Invalid("invalid workflow draft id or name".into()));
        }
        self.require_workspace(workspace)?;
        let tx = self.write()?;
        let saved: Option<(String, i64)> = tx
            .query_row(
                "SELECT COALESCE(workspace_id,'default'),revision FROM workflows WHERE id=?1",
                [workflow],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if saved.as_ref().is_some_and(|(owner, _)| owner != workspace) {
            return Err(Error::NotFound);
        }
        if update.base_revision != saved.map(|(_, rev)| rev) {
            return Err(Error::Conflict(
                "workflow revision changed while editing the draft".into(),
            ));
        }
        let prior = match read(&tx, workspace, actor, workflow) {
            Ok(draft) => Some(draft),
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        if let Some(prior) = prior.as_ref()
            && prior.summary.base_revision == update.base_revision
            && prior.document == update.document
        {
            return Ok(DraftSummary {
                workflow_id: workflow.into(),
                base_revision: prior.summary.base_revision,
                generation: prior.summary.generation,
                updated_ms: prior.summary.updated_ms,
                name: parsed.name,
            });
        }
        if prior.as_ref().map(|draft| draft.summary.generation) != update.expected_generation {
            return Err(Error::Conflict(
                "workflow draft was changed by another editor".into(),
            ));
        }
        let generation = if let Some(prior) = prior {
            prior
                .summary
                .generation
                .checked_add(1)
                .filter(|next| *next <= MAX_JSON_REVISION)
                .ok_or(Error::Capacity)?
        } else {
            let count: u32 = tx.query_row(
                "SELECT COUNT(*) FROM workflow_drafts WHERE workspace_id=?1 AND actor_id=?2",
                params![workspace, actor],
                |row| row.get(0),
            )?;
            if count >= MAX_DRAFTS {
                return Err(Error::Capacity);
            }
            1
        };
        tx.execute(
            "INSERT INTO workflow_drafts(workspace_id,actor_id,workflow_id,base_revision,generation,updated_ms,document)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(workspace_id,actor_id,workflow_id) DO UPDATE SET
                 base_revision=excluded.base_revision,generation=excluded.generation,
                 updated_ms=excluded.updated_ms,document=excluded.document",
            params![workspace, actor, workflow, update.base_revision, generation, now, text],
        )?;
        tx.commit()?;
        Ok(DraftSummary {
            workflow_id: workflow.into(),
            base_revision: update.base_revision,
            generation,
            updated_ms: now,
            name: parsed.name,
        })
    }

    pub fn remove_workflow_draft(
        &mut self,
        workspace: &str,
        actor: &str,
        workflow: &str,
        generation: i64,
    ) -> Result<()> {
        scope(workspace, actor, workflow)?;
        let tx = self.write()?;
        let draft = read(&tx, workspace, actor, workflow)?;
        if draft.summary.generation != generation {
            return Err(Error::Conflict(
                "workflow draft was changed by another editor".into(),
            ));
        }
        tx.execute(
            "DELETE FROM workflow_drafts WHERE workspace_id=?1 AND actor_id=?2 AND workflow_id=?3",
            params![workspace, actor, workflow],
        )?;
        tx.commit()?;
        Ok(())
    }
}
