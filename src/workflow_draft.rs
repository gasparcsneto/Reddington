//! Editable workflow generations stay outside the execution catalogue.

use crate::model::{Error, Publication, Result, Revision, Workflow, valid_id};
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, append_revision, decode, encode, latest_revision, revision};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA_VERSION: i64 = 33;
pub(crate) const RESTORE_SCHEMA_VERSION: i64 = 34;
const MAX_DRAFT_BYTES: usize = crate::workflow_portability::MAX_BUNDLE;
pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_drafts (
    workflow_id TEXT PRIMARY KEY,
    generation INTEGER NOT NULL CHECK(generation > 0),
    base_revision INTEGER,
    document TEXT NOT NULL,
    updated_ms INTEGER NOT NULL,
    actor TEXT NOT NULL,
    FOREIGN KEY(workflow_id, base_revision) REFERENCES revisions(workflow_id, revision)
);
CREATE TABLE workflow_draft_publications (
    workflow_id TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK(generation > 0),
    base_revision INTEGER,
    revision INTEGER NOT NULL,
    PRIMARY KEY(workflow_id, generation),
    FOREIGN KEY(workflow_id, base_revision) REFERENCES revisions(workflow_id, revision),
    FOREIGN KEY(workflow_id, revision) REFERENCES revisions(workflow_id, revision)
);
PRAGMA user_version=33;
";

pub(crate) const RESTORE_SCHEMA: &str = "
CREATE TABLE workflow_draft_restorations (
    workflow_id TEXT NOT NULL,
    request_key TEXT NOT NULL,
    actor TEXT NOT NULL,
    source_revision INTEGER NOT NULL,
    base_revision INTEGER NOT NULL,
    expected_generation INTEGER CHECK(expected_generation > 0),
    generation INTEGER NOT NULL CHECK(generation > 0),
    PRIMARY KEY(workflow_id, request_key),
    FOREIGN KEY(workflow_id, source_revision) REFERENCES revisions(workflow_id, revision),
    FOREIGN KEY(workflow_id, base_revision) REFERENCES revisions(workflow_id, revision)
);
PRAGMA user_version=34;
";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreWorkflowDraft {
    pub request_key: String,
    pub source_revision: i64,
    pub expected_revision: i64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expected_generation: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowDraftRestoration {
    pub generation: i64,
    pub source_revision: i64,
    pub base_revision: i64,
}

#[derive(Debug, Serialize)]
pub struct WorkflowDraft {
    pub generation: i64,
    pub base_revision: Option<i64>,
    pub updated_ms: i64,
    pub actor: String,
    pub workflow: Workflow,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveWorkflowDraft {
    pub expected_generation: Option<i64>,
    pub base_revision: Option<i64>,
    pub workflow: Workflow,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowDraftSummary {
    pub workflow_id: String,
    pub name: String,
    pub generation: i64,
    pub base_revision: Option<i64>,
    pub published_revision: Option<i64>,
    pub generation_publication: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowDraftPage {
    pub items: Vec<WorkflowDraftSummary>,
    pub next_after: Option<String>,
}

impl SqliteStore {
    pub fn workflow_drafts(
        &self,
        access: SkillAccess<'_>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<WorkflowDraftPage> {
        access.operator()?;
        if !(1..=50).contains(&limit) || after.is_some_and(|key| !valid_id(key)) {
            return Err(Error::Invalid("invalid workflow draft page".into()));
        }
        let mut query = self.connection.prepare(
            "SELECT d.workflow_id, substr(json_extract(d.document, '$.name'), 1, 120),
                    d.generation, d.base_revision, w.revision, p.revision
             FROM workflow_drafts d
             LEFT JOIN workflows w ON w.id=d.workflow_id
             LEFT JOIN workflow_draft_publications p
                 ON p.workflow_id=d.workflow_id AND p.generation=d.generation
             WHERE d.workflow_id > ?1 COLLATE BINARY
             ORDER BY d.workflow_id COLLATE BINARY LIMIT ?2",
        )?;
        let mut items = query
            .query_map(params![after.unwrap_or_default(), limit + 1], |row| {
                Ok(WorkflowDraftSummary {
                    workflow_id: row.get(0)?,
                    name: row.get(1)?,
                    generation: row.get(2)?,
                    base_revision: row.get(3)?,
                    published_revision: row.get(4)?,
                    generation_publication: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next_after = if items.len() > limit as usize {
            items.pop();
            items.last().map(|row| row.workflow_id.clone())
        } else {
            None
        };
        Ok(WorkflowDraftPage { items, next_after })
    }

    pub fn workflow_draft(&self, access: SkillAccess<'_>, workflow: &str) -> Result<WorkflowDraft> {
        access.operator()?;
        check_id(workflow)?;
        read(&self.connection, workflow)?.ok_or(Error::NotFound)
    }

    pub fn save_workflow_draft(
        &mut self,
        access: SkillAccess<'_>,
        request: SaveWorkflowDraft,
        now: i64,
    ) -> Result<WorkflowDraft> {
        let actor = access.operator()?;
        let document = draft_document(&request.workflow)?;
        let tx = self.write()?;
        let draft = write_draft(&tx, request, &document, actor, now)?;
        tx.commit()?;
        Ok(draft)
    }

    pub fn restore_workflow_draft(
        &mut self,
        access: SkillAccess<'_>,
        workflow: &str,
        request: RestoreWorkflowDraft,
        now: i64,
    ) -> Result<WorkflowDraftRestoration> {
        let actor = access.operator()?;
        check_id(workflow)?;
        if !valid_id(&request.request_key)
            || request.source_revision < 1
            || request.expected_revision < 1
            || request
                .expected_generation
                .is_some_and(|generation| generation < 1)
        {
            return Err(Error::Invalid("invalid workflow draft restoration".into()));
        }

        let tx = self.write()?;
        let previous: Option<(String, i64, i64, Option<i64>, i64)> = tx
            .query_row(
                "SELECT actor, source_revision, base_revision, expected_generation, generation
             FROM workflow_draft_restorations WHERE workflow_id=?1 AND request_key=?2",
                params![workflow, request.request_key],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        if let Some((
            recorded_actor,
            source_revision,
            base_revision,
            expected_generation,
            generation,
        )) = previous
        {
            if recorded_actor != actor
                || source_revision != request.source_revision
                || base_revision != request.expected_revision
                || expected_generation != request.expected_generation
            {
                return Err(Error::Conflict(
                    "workflow restoration request has different parameters".into(),
                ));
            }
            return Ok(WorkflowDraftRestoration {
                generation,
                source_revision,
                base_revision,
            });
        }

        let source = revision(&tx, workflow, Some(request.source_revision))?.workflow;
        let active_ir: Option<u32> = tx
            .query_row(
                "SELECT p.ir_version FROM workflows w JOIN revisions p
               ON p.workflow_id=w.id AND p.revision=w.revision
             WHERE w.id=?1 AND w.revision=?2",
                params![workflow, request.expected_revision],
                |row| row.get(0),
            )
            .optional()?;
        let active_ir = active_ir
            .ok_or_else(|| Error::Conflict("workflow published revision changed".into()))?;
        if active_ir == 2 || source.schema_version == 2 {
            return Err(Error::Forbidden);
        }
        let document = draft_document(&source)?;
        let draft = write_draft(
            &tx,
            SaveWorkflowDraft {
                workflow: source,
                expected_generation: request.expected_generation,
                base_revision: Some(request.expected_revision),
            },
            &document,
            actor,
            now,
        )?;
        tx.execute(
            "INSERT INTO workflow_draft_restorations
             (workflow_id,request_key,actor,source_revision,base_revision,expected_generation,generation)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![workflow,request.request_key,actor,request.source_revision,request.expected_revision,
                    request.expected_generation,draft.generation],
        )?;
        tx.commit()?;
        Ok(WorkflowDraftRestoration {
            generation: draft.generation,
            source_revision: request.source_revision,
            base_revision: request.expected_revision,
        })
    }

    pub fn publish_workflow_draft(
        &mut self,
        access: SkillAccess<'_>,
        workflow: &str,
        generation: i64,
        expected_revision: Option<i64>,
    ) -> Result<Revision> {
        access.operator()?;
        check_id(workflow)?;
        let tx = self.write()?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT revision FROM workflow_draft_publications
             WHERE workflow_id=?1 AND generation=?2 AND base_revision IS ?3",
                params![workflow, generation, expected_revision],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(number) = existing {
            return revision(&tx, workflow, Some(number));
        }
        let draft = read(&tx, workflow)?.ok_or(Error::NotFound)?;
        if draft.generation != generation || draft.base_revision != expected_revision {
            return Err(Error::Conflict(
                "workflow draft generation or published revision changed".into(),
            ));
        }
        draft.workflow.validate_manual()?;
        let published = append_revision(
            &tx,
            Publication {
                workflow: draft.workflow,
                expected_revision,
            },
        )?;
        tx.execute(
            "INSERT INTO workflow_draft_publications(workflow_id,generation,base_revision,revision)
             VALUES (?1,?2,?3,?4)",
            params![workflow, generation, expected_revision, published.revision],
        )?;
        tx.commit()?;
        Ok(published)
    }
}

fn draft_document(workflow: &Workflow) -> Result<String> {
    check_id(&workflow.id)?;
    let document = encode(workflow)?;
    if document.len() > MAX_DRAFT_BYTES {
        return Err(Error::Invalid(
            "workflow draft exceeds the document byte limit".into(),
        ));
    }
    Ok(document)
}

fn write_draft(
    tx: &Transaction<'_>,
    request: SaveWorkflowDraft,
    document: &str,
    actor: &str,
    now: i64,
) -> Result<WorkflowDraft> {
    let workflow = request.workflow;
    let current: Option<i64> = tx
        .query_row(
            "SELECT generation FROM workflow_drafts WHERE workflow_id=?1",
            [&workflow.id],
            |row| row.get(0),
        )
        .optional()?;
    if request.expected_generation != current
        || request.base_revision != latest_revision(tx, &workflow.id)?
    {
        return Err(Error::Conflict(
            "workflow draft generation or published revision changed".into(),
        ));
    }
    let generation = current
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| Error::Conflict("workflow draft generation exhausted".into()))?;
    tx.execute(
        "INSERT INTO workflow_drafts(workflow_id,generation,base_revision,document,updated_ms,actor)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(workflow_id) DO UPDATE SET generation=excluded.generation,
            base_revision=excluded.base_revision,document=excluded.document,
            updated_ms=excluded.updated_ms,actor=excluded.actor",
        params![workflow.id,generation,request.base_revision,document,now,actor],
    )?;
    Ok(WorkflowDraft {
        generation,
        base_revision: request.base_revision,
        updated_ms: now,
        actor: actor.into(),
        workflow,
    })
}

fn check_id(workflow: &str) -> Result<()> {
    if valid_id(workflow) {
        Ok(())
    } else {
        Err(Error::Invalid("invalid workflow ID".into()))
    }
}

fn read(db: &Connection, workflow_id: &str) -> Result<Option<WorkflowDraft>> {
    let row = db
        .query_row(
            "SELECT generation,base_revision,updated_ms,actor,document
         FROM workflow_drafts WHERE workflow_id=?1",
            [workflow_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    row.map(|(generation, base_revision, updated_ms, actor, document)| {
        Ok(WorkflowDraft {
            generation,
            base_revision,
            updated_ms,
            actor,
            workflow: decode(&document)?,
        })
    })
    .transpose()
}
