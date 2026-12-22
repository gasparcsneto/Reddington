//! Explicit PostgreSQL storage for pure IR v1 workflows.

use crate::model::{
    Admission, Error, Event, MAX_OPEN_RUNS, NodeKind, Publication, Result, Revision, StartRun,
    Workflow, WorkflowSummary, decode, encode, valid_id, validate_payload,
};
use crate::ports::{ExecutionEvents, WorkflowStore};
use postgres::{Client, GenericClient, Transaction};
#[cfg(unix)]
use postgres::{Config, NoTls};
use std::cell::RefCell;
#[cfg(unix)]
use std::{path::Path, time::Duration};

mod leases;
mod queue;
#[cfg(all(unix, feature = "postgres-tls"))]
mod tcp_tls;
#[cfg(all(unix, feature = "postgres-tls"))]
pub use tcp_tls::{ClientCertificate, TcpTlsEndpoint};
#[cfg(unix)]
mod worker_identity;
#[cfg(unix)]
pub use worker_identity::LocalWorkerSession;

#[cfg(unix)]
const SESSION_OPTIONS: &str =
    "-c search_path=pg_catalog,reddington_pure -c statement_timeout=5000 -c lock_timeout=2500";

const SCHEMA_VERSION: i32 = 4;

const INITIAL_SCHEMA: &str = include_str!("postgres_admission/0001-publication.sql");

const LEASE_SCHEMA: &str = include_str!("postgres_admission/0002-leases.sql");
const QUEUE_SCHEMA: &str = include_str!("postgres_admission/0003-queue.sql");
const WORKER_SCHEMA: &str = include_str!("postgres_admission/0004-worker-principal.sql");

fn storage_error(error: postgres::Error) -> Error {
    match error.code() {
        Some(code) => Error::Storage(format!(
            "PostgreSQL queue operation failed ({})",
            code.code()
        )),
        None => Error::Storage("PostgreSQL queue operation failed".into()),
    }
}

fn ensure_version(client: &mut impl GenericClient, statement: &str) -> Result<()> {
    let version = client
        .query_opt(statement, &[])
        .map_err(storage_error)?
        .map(|row| row.get::<_, i32>(0));
    if version != Some(SCHEMA_VERSION) {
        return Err(Error::Storage("unsupported PostgreSQL queue schema".into()));
    }
    Ok(())
}

fn ensure_pure(workflow: &Workflow) -> Result<()> {
    if workflow.schema_version != 1
        || workflow
            .nodes
            .iter()
            .any(|node| !matches!(node.kind, NodeKind::Manual | NodeKind::Set))
    {
        return Err(Error::Forbidden);
    }
    workflow.validate()
}

fn load_revision(
    client: &mut impl GenericClient,
    id: &str,
    revision: Option<i64>,
) -> Result<Revision> {
    let row = client.query_opt(
        "SELECT revision,document FROM reddington_pure.revisions
         WHERE workflow_id=$1 AND revision=COALESCE($2,(SELECT revision FROM reddington_pure.workflows WHERE id=$1))",
        &[&id, &revision],
    ).map_err(storage_error)?.ok_or(Error::NotFound)?;
    let document: String = row.get(1);
    Ok(Revision {
        revision: row.get(0),
        workflow: decode(&document)?,
    })
}

/// Run the initial schema migration explicitly with a role allowed to create its objects.
pub fn migrate(client: &mut Client) -> Result<()> {
    let mut tx = client.transaction().map_err(storage_error)?;
    tx.batch_execute(
        "SELECT pg_catalog.pg_advisory_xact_lock(1854129, 148);
         CREATE SCHEMA IF NOT EXISTS reddington_pure;
         CREATE TABLE IF NOT EXISTS reddington_pure.metadata (
             singleton BOOLEAN PRIMARY KEY CHECK(singleton), version INTEGER NOT NULL
         );
         INSERT INTO reddington_pure.metadata VALUES (TRUE, 1) ON CONFLICT DO NOTHING;",
    )
    .map_err(storage_error)?;
    let version: i32 = tx
        .query_one(
            "SELECT version FROM reddington_pure.metadata WHERE singleton FOR UPDATE",
            &[],
        )
        .map_err(storage_error)?
        .get(0);
    match version {
        1 => {
            tx.batch_execute(INITIAL_SCHEMA).map_err(storage_error)?;
            tx.batch_execute(LEASE_SCHEMA).map_err(storage_error)?;
            tx.batch_execute(QUEUE_SCHEMA).map_err(storage_error)?;
            tx.batch_execute(WORKER_SCHEMA).map_err(storage_error)?;
        }
        2 => {
            tx.batch_execute(QUEUE_SCHEMA).map_err(storage_error)?;
            tx.batch_execute(WORKER_SCHEMA).map_err(storage_error)?;
        }
        3 => tx.batch_execute(WORKER_SCHEMA).map_err(storage_error)?,
        SCHEMA_VERSION => {}
        _ => return Err(Error::Storage("unsupported PostgreSQL queue schema".into())),
    }
    tx.commit().map_err(storage_error)
}

pub struct PostgresAdmissionStore {
    client: RefCell<Client>,
    lease_principal: Option<String>,
}

impl PostgresAdmissionStore {
    /// Open the experimental store on a caller-selected local PostgreSQL Unix socket.
    #[cfg(unix)]
    pub fn connect_unix(socket: &Path, port: u16, database: &str, role: &str) -> Result<Self> {
        Self::attach(connect_unix(socket, port, database, role)?)
    }

    /// Attach to an initialized cluster using a connection supplied by the caller.
    pub fn attach(mut client: Client) -> Result<Self> {
        ensure_version(
            &mut client,
            "SELECT version FROM reddington_pure.metadata WHERE singleton",
        )?;
        Ok(Self {
            client: RefCell::new(client),
            lease_principal: None,
        })
    }

    /// Admit the pure run and persist the initial steps and event in one transaction.
    pub fn submit(&mut self, request: StartRun, now: i64) -> Result<Admission> {
        validate_payload(&request.input)?;
        if request
            .idempotency_key
            .as_deref()
            .is_some_and(|key| !valid_id(key))
        {
            return Err(Error::Invalid("invalid idempotency key".into()));
        }
        let input = encode(&request.input)?;
        let mut tx = self.writer_transaction()?;
        if let Some(key) = request.idempotency_key.as_ref() {
            let row = tx.query_opt(
                "SELECT id,revision,input FROM reddington_pure.runs WHERE workflow_id=$1 AND idempotency_key=$2",
                &[&request.workflow_id,&key],
            ).map_err(storage_error)?;
            if let Some(row) = row {
                let run_id = row.get(0);
                let revision = row.get(1);
                let previous: String = row.get(2);
                if previous != input || request.revision.is_some_and(|number| number != revision) {
                    return Err(Error::Conflict(
                        "idempotency key already has another input or revision".into(),
                    ));
                }
                ensure_pure(
                    &load_revision(&mut tx, &request.workflow_id, Some(revision))?.workflow,
                )?;
                tx.commit().map_err(storage_error)?;
                return Ok(Admission {
                    run_id,
                    revision,
                    reused: true,
                });
            }
        }
        let selected = load_revision(&mut tx, &request.workflow_id, request.revision)?;
        ensure_pure(&selected.workflow)?;
        check_capacity(&mut tx)?;
        let run_id = enqueue(&mut tx, &request, &selected, &input, now, None)?;
        tx.commit().map_err(storage_error)?;
        Ok(Admission {
            run_id,
            revision: selected.revision,
            reused: false,
        })
    }
}

#[cfg(unix)]
fn connect_unix(socket: &Path, port: u16, database: &str, role: &str) -> Result<Client> {
    if !socket.is_absolute() || port == 0 || database.is_empty() || role.is_empty() {
        return Err(Error::Invalid(
            "invalid local PostgreSQL configuration".into(),
        ));
    }
    Config::new()
        .host_path(socket)
        .port(port)
        .dbname(database)
        .user(role)
        .connect_timeout(Duration::from_secs(3))
        .options(SESSION_OPTIONS)
        .connect(NoTls)
        .map_err(storage_error)
}

fn check_capacity(tx: &mut Transaction<'_>) -> Result<()> {
    let open: i64 = tx
        .query_one(
            "SELECT count(*) FROM reddington_pure.runs WHERE state IN ('queued','running')",
            &[],
        )
        .map_err(storage_error)?
        .get(0);
    if open >= i64::from(MAX_OPEN_RUNS) {
        return Err(Error::Capacity);
    }
    Ok(())
}

fn enqueue(
    tx: &mut Transaction<'_>,
    request: &StartRun,
    selected: &Revision,
    input: &str,
    now: i64,
    replay_of: Option<i64>,
) -> Result<i64> {
    let run: i64 = tx.query_one(
        "INSERT INTO reddington_pure.runs(workflow_id,revision,idempotency_key,input,state,created_ms,replay_of)
         VALUES($1,$2,$3,$4,'queued',$5,$6) RETURNING id",
        &[&request.workflow_id,&selected.revision,&request.idempotency_key,&input,&now,&replay_of],
    ).map_err(storage_error)?.get(0);
    for node in &selected.workflow.nodes {
        let parent = selected
            .workflow
            .edges
            .iter()
            .find(|edge| edge.to == node.id)
            .map(|edge| &edge.from);
        let state = if parent.is_some() { "waiting" } else { "ready" };
        tx.execute(
            "INSERT INTO reddington_pure.steps(run_id,node_id,parent_id,state,ready_ms) VALUES($1,$2,$3,$4,$5)",
            &[&run,&node.id,&parent,&state,&now],
        ).map_err(storage_error)?;
    }
    tx.execute(
        "INSERT INTO reddington_pure.events(run_id,sequence,kind,time_ms) VALUES($1,1,'run.queued',$2)",
        &[&run,&now],
    ).map_err(storage_error)?;
    Ok(run)
}

impl WorkflowStore for PostgresAdmissionStore {
    fn publish(&mut self, publication: Publication) -> Result<Revision> {
        let workflow = publication.workflow;
        ensure_pure(&workflow)?;
        let document = encode(&workflow)?;
        let mut tx = self.client.get_mut().transaction().map_err(storage_error)?;
        ensure_version(
            &mut tx,
            "SELECT version FROM reddington_pure.metadata WHERE singleton FOR SHARE",
        )?;
        tx.execute(
            "INSERT INTO reddington_pure.workflows(id,name) VALUES($1,$2) ON CONFLICT(id) DO NOTHING",
            &[&workflow.id,&workflow.name],
        ).map_err(storage_error)?;
        let current: Option<i64> = tx
            .query_one(
                "SELECT revision FROM reddington_pure.workflows WHERE id=$1 FOR UPDATE",
                &[&workflow.id],
            )
            .map_err(storage_error)?
            .get(0);
        if current != publication.expected_revision {
            return Err(Error::Conflict("workflow revision has changed".into()));
        }
        let revision = current
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| Error::Conflict("workflow revision sequence exhausted".into()))?;
        tx.execute(
            "INSERT INTO reddington_pure.revisions(workflow_id,revision,document) VALUES($1,$2,$3)",
            &[&workflow.id, &revision, &document],
        )
        .map_err(storage_error)?;
        tx.execute(
            "UPDATE reddington_pure.workflows SET name=$2,revision=$3 WHERE id=$1",
            &[&workflow.id, &workflow.name, &revision],
        )
        .map_err(storage_error)?;
        tx.commit().map_err(storage_error)?;
        Ok(Revision { revision, workflow })
    }

    fn revision(&self, id: &str, number: Option<i64>) -> Result<Revision> {
        load_revision(&mut *self.client.borrow_mut(), id, number)
    }

    fn workflows(&self) -> Result<Vec<WorkflowSummary>> {
        let rows = self.client.borrow_mut().query(
            "SELECT id,name,revision FROM reddington_pure.workflows WHERE revision IS NOT NULL ORDER BY id COLLATE \"C\"",
            &[],
        ).map_err(storage_error)?;
        Ok(rows
            .into_iter()
            .map(|row| WorkflowSummary {
                id: row.get(0),
                name: row.get(1),
                revision: row.get(2),
                schema_version: 1,
            })
            .collect())
    }
}

impl ExecutionEvents for PostgresAdmissionStore {
    fn events(&self, run_id: i64, after: i64, limit: u32) -> Result<Vec<Event>> {
        let mut client = self.client.borrow_mut();
        if client
            .query_opt(
                "SELECT id FROM reddington_pure.runs WHERE id=$1",
                &[&run_id],
            )
            .map_err(storage_error)?
            .is_none()
        {
            return Err(Error::NotFound);
        }
        let limit = i64::from(limit.clamp(1, 200));
        let rows = client
            .query(
                "SELECT sequence,kind,time_ms,node_id,worker FROM reddington_pure.events
             WHERE run_id=$1 AND sequence>$2 ORDER BY sequence LIMIT $3",
                &[&run_id, &after, &limit],
            )
            .map_err(storage_error)?;
        Ok(rows
            .into_iter()
            .map(|row| Event {
                sequence: row.get(0),
                run_id,
                kind: row.get(1),
                time_ms: row.get(2),
                node_id: row.get(3),
                worker: row.get(4),
                approval_generation: None,
                operator: None,
                branch: None,
                route: None,
                decision: None,
                wake_ms: None,
                batch_first: None,
                batch_next: None,
                related_run: None,
            })
            .collect())
    }
}
