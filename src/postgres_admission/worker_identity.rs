use super::{PostgresAdmissionStore, connect_unix, storage_error};
use crate::model::{Claim, Error, Payload, Result, valid_id};
use crate::ports::Failure;
use postgres::Client;
use std::path::Path;

/// Broker-side operations for a worker authenticated at the same local PostgreSQL endpoint.
///
/// Only the trusted local broker supplies the coordinator role and connection configuration.
/// Worker requests use this narrow session after authentication.
pub struct LocalWorkerSession {
    queue: PostgresAdmissionStore,
    identity: Client,
}

impl LocalWorkerSession {
    pub fn connect(
        socket: &Path,
        port: u16,
        database: &str,
        coordinator_role: &str,
        worker_role: &str,
    ) -> Result<Self> {
        let mut identity = connect_unix(socket, port, database, worker_role)?;
        let principal = authenticated_principal(&mut identity)?;
        let mut queue =
            PostgresAdmissionStore::connect_unix(socket, port, database, coordinator_role)?;
        queue.lease_principal = Some(principal);
        Ok(Self { queue, identity })
    }

    pub fn claim(&mut self) -> Result<Option<Claim>> {
        let (queue, principal) = self.queue()?;
        queue.claim_pure(&principal)
    }

    pub fn heartbeat(&mut self, claim: &Claim) -> Result<i64> {
        self.queue()?.0.heartbeat_pure(claim)
    }

    pub fn finish(&mut self, claim: &Claim, output: &Payload) -> Result<()> {
        self.queue()?.0.finish_pure(claim, output)
    }

    pub fn fail(&mut self, claim: &Claim, failure: Failure) -> Result<()> {
        self.queue()?.0.fail_pure(claim, failure)
    }

    fn queue(&mut self) -> Result<(&mut PostgresAdmissionStore, String)> {
        let current = authenticated_principal(&mut self.identity)?;
        if self.queue.lease_principal.as_deref() != Some(current.as_str()) {
            return Err(Error::Forbidden);
        }
        Ok((&mut self.queue, current))
    }
}

fn authenticated_principal(client: &mut Client) -> Result<String> {
    let row = client
        .query_opt(
            "SELECT worker.rolname::text FROM pg_catalog.pg_roles worker
         JOIN pg_catalog.pg_roles allowed ON allowed.rolname='rdd_worker_lease'
         WHERE worker.rolname=session_user AND session_user=current_user AND worker.rolcanlogin
         AND NOT worker.rolsuper AND pg_catalog.pg_has_role(worker.oid,allowed.oid,'MEMBER')",
            &[],
        )
        .map_err(storage_error)?
        .ok_or(Error::Forbidden)?;
    let principal: String = row.get(0);
    if !valid_id(&principal) {
        return Err(Error::Forbidden);
    }
    Ok(principal)
}
