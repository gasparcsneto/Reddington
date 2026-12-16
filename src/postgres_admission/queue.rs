use super::leases::event;
use super::{
    PostgresAdmissionStore, check_capacity, enqueue, ensure_pure, load_revision, storage_error,
};
use crate::model::{
    Admission, Claim, EngineStats, Error, MAX_OPEN_RUNS, Payload, Result, RunSummary, RunView,
    StartRun, StepView, decode,
};
use crate::ports::{ExecutionQueue, Failure};
use postgres::{IsolationLevel, Row, Transaction};
use std::collections::BTreeMap;

impl ExecutionQueue for PostgresAdmissionStore {
    fn submit(&mut self, request: StartRun, now: i64) -> Result<Admission> {
        PostgresAdmissionStore::submit(self, request, now)
    }

    fn run(&self, id: i64) -> Result<RunView> {
        let mut client = self.client.borrow_mut();
        let mut tx = client
            .build_transaction()
            .read_only(true)
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()
            .map_err(storage_error)?;
        let view = run_view(&mut tx, id)?;
        tx.commit().map_err(storage_error)?;
        Ok(view)
    }

    fn runs(&self, workflow_id: &str, before: i64) -> Result<Vec<RunSummary>> {
        let rows = self
            .client
            .borrow_mut()
            .query(
                "SELECT id,revision,state,created_ms FROM reddington_pure.runs
             WHERE workflow_id=$1 AND id<$2 ORDER BY id DESC LIMIT 50",
                &[&workflow_id, &before],
            )
            .map_err(storage_error)?;
        Ok(rows
            .into_iter()
            .map(|row| RunSummary {
                id: row.get(0),
                revision: row.get(1),
                state: row.get(2),
                created_ms: row.get(3),
                expired_ms: None,
                partial_target: None,
            })
            .collect())
    }

    fn replay(&mut self, id: i64, now: i64) -> Result<Admission> {
        let mut tx = self.writer_transaction()?;
        let row = run_row(&mut tx, id)?;
        let state: String = row.get(2);
        if matches!(state.as_str(), "queued" | "running") {
            return Err(Error::Conflict(
                "finish or cancel the source run before replay".into(),
            ));
        }
        let workflow_id: String = row.get(0);
        let revision: i64 = row.get(1);
        let input: String = row.get(5);
        let selected = load_revision(&mut tx, &workflow_id, Some(revision))?;
        ensure_pure(&selected.workflow)?;
        check_capacity(&mut tx)?;
        let request = StartRun {
            workflow_id,
            input: decode(&input)?,
            idempotency_key: None,
            revision: Some(revision),
        };
        let run_id = enqueue(&mut tx, &request, &selected, &input, now, Some(id))?;
        event(&mut tx, run_id, None, "run.replayed", now, None)?;
        tx.commit().map_err(storage_error)?;
        Ok(Admission {
            run_id,
            revision,
            reused: false,
        })
    }

    fn cancel(&mut self, id: i64, now: i64) -> Result<RunView> {
        let mut tx = self.writer_transaction()?;
        let state: String = run_row(&mut tx, id)?.get(2);
        match state.as_str() {
            "queued" | "running" => {
                tx.execute(
                    "UPDATE reddington_pure.runs SET state='cancelled',finished_ms=$2 WHERE id=$1",
                    &[&id, &now],
                )
                .map_err(storage_error)?;
                tx.execute(
                    "UPDATE reddington_pure.steps SET state='cancelled',worker=NULL,worker_principal=NULL,deadline_ms=NULL
                     WHERE run_id=$1 AND state IN ('waiting','ready','leased')",
                    &[&id],
                ).map_err(storage_error)?;
                event(&mut tx, id, None, "run.cancelled", now, None)?;
            }
            "cancelled" => {}
            _ => {
                return Err(Error::Conflict(
                    "run has already reached a terminal state".into(),
                ));
            }
        }
        let view = run_view(&mut tx, id)?;
        tx.commit().map_err(storage_error)?;
        Ok(view)
    }

    fn stats(&self) -> Result<EngineStats> {
        let row = self.client.borrow_mut().query_one(
            "SELECT count(*) FILTER (WHERE state='queued'),count(*) FILTER (WHERE state='running'),
             count(*) FILTER (WHERE state='succeeded'),count(*) FILTER (WHERE state='dead_letter'),
             count(*) FILTER (WHERE state='cancelled') FROM reddington_pure.runs",
            &[],
        ).map_err(storage_error)?;
        let count = |column| {
            u32::try_from(row.get::<_, i64>(column))
                .map_err(|_| Error::Storage("PostgreSQL run count exceeds supported range".into()))
        };
        Ok(EngineStats {
            queued: count(0)?,
            running: count(1)?,
            succeeded: count(2)?,
            dead_letter: count(3)?,
            cancelled: count(4)?,
            capacity: MAX_OPEN_RUNS,
        })
    }

    // PostgreSQL is the lease clock authority. The caller's time can differ from the database.
    fn claim(&mut self, worker: &str, _now: i64) -> Result<Option<Claim>> {
        self.claim_pure(worker)
    }

    fn heartbeat_with_clock(&mut self, claim: &Claim, _clock: &dyn Fn() -> i64) -> Result<i64> {
        self.heartbeat_pure(claim)
    }

    fn finish_with_clock(
        &mut self,
        claim: &Claim,
        output: &Payload,
        _clock: &dyn Fn() -> i64,
    ) -> Result<()> {
        self.finish_pure(claim, output)
    }

    fn fail_with_clock(
        &mut self,
        claim: &Claim,
        cause: Failure,
        _clock: &dyn Fn() -> i64,
    ) -> Result<()> {
        self.fail_pure(claim, cause)
    }
}

fn run_row(tx: &mut Transaction<'_>, id: i64) -> Result<Row> {
    tx.query_opt(
        "SELECT workflow_id,revision,state,created_ms,finished_ms,input,replay_of FROM reddington_pure.runs WHERE id=$1",
        &[&id],
    ).map_err(storage_error)?.ok_or(Error::NotFound)
}

fn run_view(tx: &mut Transaction<'_>, id: i64) -> Result<RunView> {
    let row = run_row(tx, id)?;
    let workflow_id: String = row.get(0);
    let number: i64 = row.get(1);
    let workflow = load_revision(tx, &workflow_id, Some(number))?.workflow;
    ensure_pure(&workflow)?;
    let rows = tx
        .query(
            "SELECT node_id,state,attempt,output,failure FROM reddington_pure.steps
         WHERE run_id=$1 ORDER BY node_id COLLATE \"C\"",
            &[&id],
        )
        .map_err(storage_error)?;
    let mut steps = Vec::with_capacity(rows.len());
    let mut output = BTreeMap::new();
    for row in rows {
        let node_id: String = row.get(0);
        let raw: Option<String> = row.get(3);
        let decoded = raw.as_deref().map(decode).transpose()?;
        if let Some(value) = &decoded
            && !workflow.edges.iter().any(|edge| edge.from == node_id)
        {
            output.insert(node_id.clone(), Payload::clone(value));
        }
        steps.push(StepView {
            node_id,
            state: row.get(1),
            attempt: u32::try_from(row.get::<_, i32>(2))
                .map_err(|_| Error::Storage("invalid PostgreSQL attempt count".into()))?,
            output: decoded,
            failure: row.get(4),
            chosen_port: None,
            chosen_route: None,
            skipped_by: None,
            wake_ms: None,
            timer_state: None,
            batch: None,
            child_run: None,
        });
    }
    let input: String = row.get(5);
    Ok(RunView {
        id,
        workflow_id,
        revision: number,
        state: row.get(2),
        created_ms: row.get(3),
        finished_ms: row.get(4),
        replay_of: row.get(6),
        parent_run: None,
        partial: None,
        failure_delivery: None,
        failure_source: None,
        input: decode(&input)?,
        output,
        steps,
    })
}
