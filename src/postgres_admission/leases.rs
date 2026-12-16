use super::{PostgresAdmissionStore, ensure_pure, ensure_version, load_revision, storage_error};
use crate::model::{
    Claim, Error, LEASE_MS, MAX_ATTEMPTS, Payload, Result, decode, encode, valid_id,
    validate_payload,
};
use crate::ports::Failure;
use postgres::Transaction;

impl PostgresAdmissionStore {
    /// Claim a pure node using the database clock and the experimental writer lock.
    pub fn claim_pure(&mut self, worker: &str) -> Result<Option<Claim>> {
        let principal = self.lease_principal.clone();
        let worker = principal.as_deref().unwrap_or(worker);
        if !valid_id(worker) {
            return Err(Error::Invalid("invalid worker id".into()));
        }
        let mut tx = self.writer_transaction()?;
        let now = database_time(&mut tx)?;
        recover_expired(&mut tx, now)?;
        let ready = tx.query_opt(
            "SELECT s.run_id,s.node_id,s.parent_id,s.epoch,s.attempt,r.workflow_id,r.revision,r.input
             FROM reddington_pure.steps s JOIN reddington_pure.runs r ON r.id=s.run_id
             WHERE s.state='ready' AND s.ready_ms<=$1 AND r.state IN ('queued','running')
             ORDER BY s.ready_ms,s.run_id,s.node_id COLLATE \"C\" LIMIT 1",
            &[&now],
        ).map_err(storage_error)?;
        let Some(row) = ready else {
            tx.commit().map_err(storage_error)?;
            return Ok(None);
        };
        let run = row.get::<_, i64>(0);
        let node_id = row.get::<_, String>(1);
        let parent = row.get::<_, Option<String>>(2);
        let epoch = row
            .get::<_, i64>(3)
            .checked_add(1)
            .ok_or_else(|| Error::Storage("PostgreSQL lease epoch exhausted".into()))?;
        let attempt = attempt_count(row.get(4))? + 1;
        let workflow_id = row.get::<_, String>(5);
        let revision = row.get::<_, i64>(6);
        let workflow = load_revision(&mut tx, &workflow_id, Some(revision))?.workflow;
        ensure_pure(&workflow)?;
        let node = workflow
            .node(&node_id)
            .cloned()
            .ok_or_else(|| Error::Storage("node not in PostgreSQL workflow revision".into()))?;
        let input: String = if let Some(parent) = parent {
            tx.query_one(
                "SELECT output FROM reddington_pure.steps WHERE run_id=$1 AND node_id=$2 AND state='succeeded'",
                &[&run,&parent],
            ).map_err(storage_error)?.get(0)
        } else {
            row.get(7)
        };
        let input = decode(&input)?;
        let deadline = now.saturating_add(LEASE_MS);
        tx.execute(
            "UPDATE reddington_pure.steps SET state='leased',worker=$3,epoch=epoch+1,attempt=attempt+1,deadline_ms=$4,worker_principal=$5
             WHERE run_id=$1 AND node_id=$2",
            &[&run,&node_id,&worker,&deadline,&principal],
        ).map_err(storage_error)?;
        let started = tx
            .execute(
                "UPDATE reddington_pure.runs SET state='running' WHERE id=$1 AND state='queued'",
                &[&run],
            )
            .map_err(storage_error)?;
        if started != 0 {
            event(&mut tx, run, None, "run.started", now, None)?;
        }
        event(
            &mut tx,
            run,
            Some(&node_id),
            "step.claimed",
            now,
            Some(worker),
        )?;
        tx.commit().map_err(storage_error)?;
        Ok(Some(Claim {
            run_id: run,
            node,
            input,
            worker: worker.to_owned(),
            epoch,
            attempt,
            deadline_ms: deadline,
        }))
    }

    /// Renew a currently owned lease.
    pub fn heartbeat_pure(&mut self, claim: &Claim) -> Result<i64> {
        let (mut tx, now, _) = self.locked_lease(claim)?;
        let deadline = now.saturating_add(LEASE_MS);
        tx.execute(
            "UPDATE reddington_pure.steps SET deadline_ms=$3 WHERE run_id=$1 AND node_id=$2",
            &[&claim.run_id, &claim.node.id, &deadline],
        )
        .map_err(storage_error)?;
        tx.commit().map_err(storage_error)?;
        Ok(deadline)
    }

    /// Commit a pure node result, release successors and write lifecycle events atomically.
    pub fn finish_pure(&mut self, claim: &Claim, output: &Payload) -> Result<()> {
        validate_payload(output)?;
        let output = encode(output)?;
        let run = claim.run_id;
        let node = claim.node.id.as_str();
        let (mut tx, now, _) = self.locked_lease(claim)?;
        tx.execute(
            "UPDATE reddington_pure.steps SET state='succeeded',output=$3,worker=NULL,worker_principal=NULL,deadline_ms=NULL,failure=NULL
             WHERE run_id=$1 AND node_id=$2",
            &[&run,&node,&output],
        ).map_err(storage_error)?;
        event(&mut tx, run, Some(node), "step.succeeded", now, None)?;
        tx.execute(
            "UPDATE reddington_pure.steps SET state='ready',ready_ms=$3
             WHERE run_id=$1 AND parent_id=$2 AND state='waiting'",
            &[&run, &node, &now],
        )
        .map_err(storage_error)?;
        let completed = tx.execute(
            "UPDATE reddington_pure.runs SET state='succeeded',finished_ms=$2 WHERE id=$1 AND state='running'
             AND NOT EXISTS(SELECT 1 FROM reddington_pure.steps WHERE run_id=$1 AND state!='succeeded')",
            &[&run,&now],
        ).map_err(storage_error)?;
        if completed != 0 {
            event(&mut tx, run, None, "run.succeeded", now, None)?;
        }
        tx.commit().map_err(storage_error)
    }

    /// Schedule a bounded retry or durably move the failed run to dead letter.
    pub fn fail_pure(&mut self, claim: &Claim, cause: Failure) -> Result<()> {
        let run = claim.run_id;
        let node = claim.node.id.as_str();
        let (mut tx, now, attempt) = self.locked_lease(claim)?;
        if cause.retryable() && attempt < MAX_ATTEMPTS {
            let ready = now.saturating_add(100 * 2_i64.pow(attempt - 1));
            tx.execute(
                "UPDATE reddington_pure.steps SET state='ready',ready_ms=$3,failure=$4,worker=NULL,worker_principal=NULL,deadline_ms=NULL
                 WHERE run_id=$1 AND node_id=$2",
                &[&run,&node,&ready,&cause.code()],
            ).map_err(storage_error)?;
            event(&mut tx, run, Some(node), "step.retry_scheduled", now, None)?;
        } else {
            dead_letter(&mut tx, run, node, cause.code(), now)?;
        }
        tx.commit().map_err(storage_error)
    }

    pub(super) fn writer_transaction(&mut self) -> Result<Transaction<'_>> {
        let mut tx = self.client.get_mut().transaction().map_err(storage_error)?;
        ensure_version(
            &mut tx,
            "SELECT version FROM reddington_pure.metadata WHERE singleton FOR UPDATE",
        )?;
        Ok(tx)
    }

    fn locked_lease(&mut self, claim: &Claim) -> Result<(Transaction<'_>, i64, u32)> {
        let principal = self.lease_principal.clone();
        let worker = principal.as_deref().unwrap_or(&claim.worker);
        let mut tx = self.writer_transaction()?;
        let row = tx.query_opt(
            "SELECT attempt,deadline_ms FROM reddington_pure.steps WHERE run_id=$1 AND node_id=$2 AND epoch=$3
             AND worker=$4 AND worker_principal IS NOT DISTINCT FROM $5 AND state='leased' FOR UPDATE",
            &[&claim.run_id,&claim.node.id,&claim.epoch,&worker,&principal],
        ).map_err(storage_error)?.ok_or(Error::StaleLease)?;
        let now = database_time(&mut tx)?;
        let deadline: i64 = row.get(1);
        if deadline <= now {
            return Err(Error::StaleLease);
        }
        let attempt = attempt_count(row.get(0))?;
        if attempt == 0 {
            return Err(Error::Storage("invalid PostgreSQL lease attempt".into()));
        }
        Ok((tx, now, attempt))
    }
}

fn attempt_count(attempt: i32) -> Result<u32> {
    u32::try_from(attempt).map_err(|_| Error::Storage("invalid PostgreSQL attempt count".into()))
}

fn database_time(tx: &mut Transaction<'_>) -> Result<i64> {
    // Transaction time predates any waiting for the lock. Wall time is read after the lock.
    tx.query_one(
        "SELECT floor(extract(epoch FROM pg_catalog.clock_timestamp()) * 1000)::bigint",
        &[],
    )
    .map_err(storage_error)
    .map(|row| row.get(0))
}

pub(super) fn event(
    tx: &mut Transaction<'_>,
    run: i64,
    node: Option<&str>,
    kind: &str,
    now: i64,
    worker: Option<&str>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO reddington_pure.events(run_id,sequence,node_id,kind,time_ms,worker)
         SELECT $1,COALESCE(MAX(sequence),0)+1,$2,$3,$4,$5 FROM reddington_pure.events WHERE run_id=$1",
        &[&run,&node,&kind,&now,&worker],
    ).map_err(storage_error)?;
    Ok(())
}

fn recover_expired(tx: &mut Transaction<'_>, now: i64) -> Result<()> {
    let expired = tx.query(
        "SELECT run_id,node_id,attempt FROM reddington_pure.steps WHERE state='leased' AND deadline_ms<=$1
         ORDER BY run_id,node_id COLLATE \"C\"",
        &[&now],
    ).map_err(storage_error)?;
    for row in expired {
        let run: i64 = row.get(0);
        let node: String = row.get(1);
        let attempt = attempt_count(row.get(2))?;
        let changed = tx.execute(
            "UPDATE reddington_pure.steps SET state='ready',ready_ms=$3,worker=NULL,worker_principal=NULL,deadline_ms=NULL
             WHERE run_id=$1 AND node_id=$2 AND state='leased'",
            &[&run,&node,&now],
        ).map_err(storage_error)?;
        // An earlier expired sibling can already have closed this run.
        if changed == 0 {
            continue;
        }
        event(tx, run, Some(&node), "step.lease_expired", now, None)?;
        if attempt >= MAX_ATTEMPTS {
            dead_letter(tx, run, &node, "lease_attempt_limit", now)?;
        }
    }
    Ok(())
}

fn dead_letter(
    tx: &mut Transaction<'_>,
    run: i64,
    node: &str,
    cause: &str,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE reddington_pure.steps SET state='dead_letter',failure=$3,worker=NULL,worker_principal=NULL,deadline_ms=NULL
         WHERE run_id=$1 AND node_id=$2",
        &[&run,&node,&cause],
    ).map_err(storage_error)?;
    tx.execute(
        "UPDATE reddington_pure.steps SET state='cancelled',worker=NULL,worker_principal=NULL,deadline_ms=NULL
         WHERE run_id=$1 AND state IN ('waiting','ready','leased')",
        &[&run],
    )
    .map_err(storage_error)?;
    tx.execute(
        "UPDATE reddington_pure.runs SET state='dead_letter',finished_ms=$2 WHERE id=$1",
        &[&run, &now],
    )
    .map_err(storage_error)?;
    event(tx, run, Some(node), "step.dead_letter", now, None)?;
    event(tx, run, None, "run.dead_letter", now, None)
}
