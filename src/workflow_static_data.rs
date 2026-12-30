//! Small state for code nodes, committed only when an authorized triggered run succeeds.
use crate::model::{Claim, Error, Payload, Result};
use crate::sqlite::{decode, encode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

const MAX_SCOPE_BYTES: usize = 4_096;
const CONFLICT: &str = "static data changed; this run did not publish its changes";

#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Data {
    pub workflow: Payload,
    pub node: Payload,
}

impl Data {
    pub(crate) fn validate(&self) -> Result<()> {
        for value in [&self.workflow, &self.node] {
            let encoded = encode(value)?;
            if encoded.len() > MAX_SCOPE_BYTES
                || crate::model_providers::contains_secret_material(&encoded)
            {
                return Err(Error::Invalid(
                    "static data must fit in 4096 bytes per scope and exclude secrets".into(),
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_static_admissions (
            run INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
            workspace TEXT NOT NULL REFERENCES studio_workspaces(id)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS workflow_static_values (
            workspace TEXT NOT NULL REFERENCES studio_workspaces(id),
            workflow TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
            scope TEXT NOT NULL,
            revision INTEGER NOT NULL CHECK(revision>0),
            value TEXT NOT NULL,
            PRIMARY KEY(workspace,workflow,scope)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS workflow_static_pending (
            run INTEGER NOT NULL REFERENCES workflow_static_admissions(run) ON DELETE CASCADE,
            scope TEXT NOT NULL,
            node TEXT NOT NULL,
            revision INTEGER NOT NULL CHECK(revision>=0),
            generation INTEGER NOT NULL CHECK(generation>0),
            value TEXT NOT NULL,
            PRIMARY KEY(run,scope)
        ) STRICT;
        CREATE TRIGGER IF NOT EXISTS workflow_static_discard_failed
        AFTER UPDATE OF state ON runs WHEN NEW.state IN ('cancelled','dead_letter')
        BEGIN
            DELETE FROM workflow_static_admissions WHERE run=NEW.id;
        END;",
    )?;
    Ok(())
}

pub(crate) fn admit(
    tx: &Transaction<'_>,
    run: i64,
    workflow: &crate::model::Workflow,
) -> Result<()> {
    if workflow.nodes.iter().any(|node| {
        node.kind == crate::model::NodeKind::Code
            && node.code.as_ref().is_some_and(|code| code.static_data)
    }) {
        tx.execute(
            "INSERT INTO workflow_static_admissions(run,workspace)
             SELECT ?1,COALESCE(workspace_id,'default') FROM workflows WHERE id=?2",
            params![run, workflow.id],
        )?;
    }
    Ok(())
}

struct Scope {
    revision: i64,
    generation: i64,
}

pub(crate) struct Snapshot {
    pub data: Data,
    workflow: Scope,
    node: Scope,
}

pub(crate) fn snapshot(db: &Connection, claim: &Claim) -> Result<Option<Snapshot>> {
    let tx = db.unchecked_transaction()?;
    let admission: Option<(String, String, String)> = tx
        .query_row(
            "SELECT a.workspace,r.workflow_id,COALESCE(w.workspace_id,'default')
         FROM workflow_static_admissions a JOIN runs r ON r.id=a.run
         JOIN workflows w ON w.id=r.workflow_id WHERE a.run=?1",
            [claim.run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((workspace, workflow, current)) = admission else {
        return Ok(None);
    };
    if workspace != current {
        return Err(Error::Conflict(CONFLICT.into()));
    }
    let mut scope = tx.prepare(
        "SELECT revision,generation,value FROM workflow_static_pending WHERE run=?1 AND scope=?4
         UNION ALL
         SELECT revision,0,value FROM workflow_static_values WHERE workspace=?2 AND workflow=?3 AND scope=?4
         ORDER BY generation DESC LIMIT 1",
    )?;
    let mut read = |key: &str| -> Result<(Scope, Payload)> {
        let (revision, generation, value) = scope
            .query_row(params![claim.run_id, workspace, workflow, key], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
            })
            .optional()?
            .unwrap_or_else(|| (0, 0, "{}".into()));
        Ok((
            Scope {
                revision,
                generation,
            },
            decode(&value)?,
        ))
    };
    let (workflow, workflow_data) = read("")?;
    let (node, node_data) = read(&claim.node.id)?;
    Ok(Some(Snapshot {
        data: Data {
            workflow: workflow_data,
            node: node_data,
        },
        workflow,
        node,
    }))
}

pub(crate) struct Change {
    pub before: Snapshot,
    pub after: Data,
}

impl Change {
    /// Stage the changed scopes under the same transaction and lease as the step output.
    pub(crate) fn stage(&self, tx: &Transaction<'_>, claim: &Claim) -> Result<bool> {
        let workspace_matches: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow_static_admissions a JOIN runs r ON r.id=a.run
             JOIN workflows w ON w.id=r.workflow_id WHERE a.run=?1 AND a.workspace=COALESCE(w.workspace_id,'default'))",
            [claim.run_id], |row| row.get(0),
        )?;
        if !workspace_matches {
            return Ok(false);
        }
        let scopes = [
            (
                "",
                &self.before.workflow,
                &self.before.data.workflow,
                &self.after.workflow,
            ),
            (
                claim.node.id.as_str(),
                &self.before.node,
                &self.before.data.node,
                &self.after.node,
            ),
        ];
        let changes = scopes
            .into_iter()
            .filter(|(_, _, before, after)| before != after);
        for (key, scope, _, _) in changes.clone() {
            let generation: i64 = tx.query_row(
                "SELECT COALESCE((SELECT generation FROM workflow_static_pending WHERE run=?1 AND scope=?2),0)",
                params![claim.run_id, key], |row| row.get(0),
            )?;
            if generation != scope.generation {
                return Ok(false);
            }
        }
        for (key, scope, _, value) in changes {
            let encoded = encode(value)?;
            tx.execute(
                "INSERT INTO workflow_static_pending(run,scope,node,revision,generation,value)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(run,scope) DO UPDATE SET node=excluded.node,generation=excluded.generation,value=excluded.value",
                params![claim.run_id, key, claim.node.id, scope.revision, scope.generation + 1, encoded],
            )?;
        }
        Ok(true)
    }
}

/// On conflict, leave every scope unchanged and return the code node responsible.
fn publish(tx: &Transaction<'_>, run: i64) -> Result<Option<String>> {
    let enabled: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_static_admissions WHERE run=?1)",
        [run],
        |row| row.get(0),
    )?;
    if !enabled {
        return Ok(None);
    }
    let conflict: Option<String> = tx.query_row(
        "SELECT p.node FROM workflow_static_pending p
         JOIN workflow_static_admissions a ON a.run=p.run JOIN runs r ON r.id=p.run
         JOIN workflows w ON w.id=r.workflow_id LEFT JOIN workflow_static_values v
           ON v.workspace=a.workspace AND v.workflow=r.workflow_id AND v.scope=p.scope
         WHERE p.run=?1 AND (a.workspace!=COALESCE(w.workspace_id,'default') OR p.revision!=COALESCE(v.revision,0))
         ORDER BY p.scope LIMIT 1",
        [run], |row| row.get(0),
    ).optional()?;
    if conflict.is_none() {
        tx.execute(
            "INSERT INTO workflow_static_values(workspace,workflow,scope,revision,value)
             SELECT a.workspace,r.workflow_id,p.scope,p.revision+1,p.value FROM workflow_static_pending p
             JOIN workflow_static_admissions a ON a.run=p.run JOIN runs r ON r.id=p.run WHERE p.run=?1
             ON CONFLICT(workspace,workflow,scope) DO UPDATE SET revision=excluded.revision,value=excluded.value",
            [run],
        )?;
    }
    tx.execute("DELETE FROM workflow_static_admissions WHERE run=?1", [run])?;
    Ok(conflict)
}

pub(crate) fn complete_if_idle(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let complete: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1 AND state IN ('queued','running','waiting_human')
         AND NOT EXISTS(SELECT 1 FROM steps WHERE run_id=?1 AND state NOT IN ('succeeded','skipped')))",
        [run], |row| row.get(0),
    )?;
    if !complete {
        return Ok(());
    }
    if let Some(node) = publish(tx, run)? {
        return crate::sqlite::terminal_failure(tx, run, &node, CONFLICT, now);
    }
    crate::run_annotations::capture_run_metadata(tx, run)?;
    tx.execute(
        "UPDATE runs SET state='succeeded',finished_ms=?2 WHERE id=?1",
        params![run, now],
    )?;
    crate::sqlite::event(tx, run, None, "run.succeeded", now)
}
