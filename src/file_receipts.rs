//! Receipts for files stored on behalf of a run that does not hold them yet.
//!
//! A file that arrives on a webhook or published chat is stored before its run exists, and a
//! response kept as a file is stored before its step is settled. In between
//! the server can stop, the caller can hang up, or the step can lose its
//! lease; the file would then stay in the File Vault with nothing that names
//! it. So the file's row is written together with a receipt, in one
//! transaction. The receipt is dropped by the call that hands the file to
//! its run. One that is still there after [`GRACE_MS`] is settled by
//! [`SqliteStore::recover_held_files`]: the file stays if a run holds it
//! after all, and is deleted if none does.
//!
//! What a receipt does not cover: the bytes of a file are written to disk
//! before its row is, so a server that stops between the two leaves bytes
//! no row names. Nothing can read them; they take disk space until the
//! folder is cleaned by hand. The folder is shared by every database beside
//! it, so the server does not delete what it finds no row for.

use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, Transaction, params};

/// How long a receipt may wait for its run before it is looked into. The
/// time between a file being stored and its run being queued is a few
/// database calls.
pub const GRACE_MS: i64 = 10 * 60 * 1_000;
/// How many receipts one pass looks into.
pub const BATCH: usize = 200;

/// What stored the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// An inbound run request that takes files; the run does not exist yet.
    /// The historical on-disk tag is also used for published app calls.
    Webhook,
    /// An HTTP step that keeps its response; the step is not settled yet.
    HttpResponse,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::HttpResponse => "http_response",
        }
    }
}

/// For whom a file is held until a run has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub origin: Origin,
    pub workflow_id: String,
    /// The run of the step that stores the file, when there is one already.
    pub run_id: Option<i64>,
    pub node_id: Option<String>,
}

/// What a recovery pass did with the receipts it looked into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recovered {
    /// A run holds the file after all: the receipt went, the file stayed.
    pub kept: usize,
    /// No run holds the file: it was deleted, and its receipt with it.
    pub removed: usize,
    /// The file could not be deleted; its receipt waits for the next pass.
    pub failed: usize,
}

/// The table is made where it is missing, at every start: its absence is
/// the only thing this looks at, so the database's version does not move.
pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS file_receipts(
            file_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            origin TEXT NOT NULL CHECK(origin IN ('webhook','http_response')),
            workflow_id TEXT NOT NULL,
            run_id INTEGER,
            node_id TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS file_receipts_by_age ON file_receipts(created_at);",
    )?;
    Ok(())
}

/// Writes the receipt of a file, in the transaction that writes its row.
pub(crate) fn write(
    tx: &Connection,
    file_id: &str,
    workspace_id: &str,
    hold: &Hold,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO file_receipts(file_id,workspace_id,origin,workflow_id,run_id,node_id,created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            file_id,
            workspace_id,
            hold.origin.as_str(),
            hold.workflow_id,
            hold.run_id,
            hold.node_id,
            now
        ],
    )?;
    Ok(())
}

impl SqliteStore {
    /// The files now belong to a run: their receipts go, the files stay.
    pub fn release_file_receipts(&mut self, file_ids: &[String]) -> Result<usize> {
        let mut released = 0;
        for id in file_ids {
            released += self
                .connection
                .execute("DELETE FROM file_receipts WHERE file_id=?1", [id])?;
        }
        Ok(released)
    }

    /// Deletes files no run will get, and their receipts. Only a file that
    /// still has its receipt is touched: one a run has taken is that run's.
    /// Says how many could not be deleted; their receipts stay, and the
    /// next recovery pass tries again.
    pub fn take_back_held_files(&mut self, workspace_id: &str, file_ids: &[String]) -> usize {
        let mut left = 0;
        for id in file_ids {
            let held = self
                .connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM file_receipts WHERE file_id=?1 AND workspace_id=?2)",
                    params![id, workspace_id],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap_or(false);
            if !held {
                continue;
            }
            match self.delete_workspace_file(id, Some(workspace_id)) {
                Ok(()) | Err(Error::NotFound) => {
                    if self
                        .release_file_receipts(std::slice::from_ref(id))
                        .is_err()
                    {
                        left += 1;
                    }
                }
                Err(_) => left += 1,
            }
        }
        left
    }

    /// How many files are held for a run that has not taken them.
    pub fn held_file_count(&self) -> Result<i64> {
        Ok(self
            .connection
            .query_row("SELECT COUNT(*) FROM file_receipts", [], |row| row.get(0))?)
    }

    /// Whether a run holds the file a receipt is for: a run of the workflow,
    /// queued since, whose input names the file; or the step that stored
    /// it, finished, whose output names it.
    fn receipt_is_held(&self, receipt: &Receipt) -> Result<bool> {
        let named = format!("\"{}\"", receipt.file_id);
        let held = match (receipt.origin.as_str(), receipt.run_id, &receipt.node_id) {
            ("http_response", Some(run_id), Some(node_id)) => self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM steps WHERE run_id=?1 AND node_id=?2
                 AND state='succeeded' AND instr(output, ?3) > 0)",
                params![run_id, node_id, named],
                |row| row.get(0),
            )?,
            ("webhook", _, _) => self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE workflow_id=?1 AND created_ms>=?2
                 AND instr(input, ?3) > 0)",
                params![receipt.workflow_id, receipt.created_at, named],
                |row| row.get(0),
            )?,
            _ => false,
        };
        Ok(held)
    }

    /// Settles the receipts that waited longer than `grace_ms`: after a
    /// server that stopped, a caller that hung up, or a file that could not
    /// be taken back at the time. Runs at start and with every janitor pass.
    pub fn recover_held_files(&mut self, now: i64, grace_ms: i64) -> Result<Recovered> {
        let due = {
            let mut statement = self.connection.prepare(
                "SELECT file_id,workspace_id,origin,workflow_id,run_id,node_id,created_at
                 FROM file_receipts WHERE created_at<=?1 ORDER BY created_at, file_id LIMIT ?2",
            )?;
            let rows = statement.query_map(params![now - grace_ms, BATCH as i64], |row| {
                Ok(Receipt {
                    file_id: row.get(0)?,
                    workspace_id: row.get(1)?,
                    origin: row.get(2)?,
                    workflow_id: row.get(3)?,
                    run_id: row.get(4)?,
                    node_id: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut done = Recovered::default();
        for receipt in due {
            let id = std::slice::from_ref(&receipt.file_id);
            if self.receipt_is_held(&receipt)? {
                self.release_file_receipts(id)?;
                done.kept += 1;
            } else if self.take_back_held_files(&receipt.workspace_id, id) == 0 {
                done.removed += 1;
            } else {
                done.failed += 1;
            }
        }
        Ok(done)
    }
}

struct Receipt {
    file_id: String,
    workspace_id: String,
    origin: String,
    workflow_id: String,
    run_id: Option<i64>,
    node_id: Option<String>,
    created_at: i64,
}

/// What the tests of the paths that hold files share: a store of their
/// own, a published workflow with an HTTP step, and a look at the vault.
#[cfg(test)]
pub(crate) mod testing {
    use crate::model::{Claim, Publication, StartRun};
    use crate::ports::{ExecutionQueue, WorkflowStore};
    use crate::sqlite::SqliteStore;
    use crate::worker::{PureExecutor, tick};
    use serde_json::json;
    use std::path::PathBuf;

    /// A store in a folder of its own, removed with the guard.
    pub(crate) struct Home(pub PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn store(name: &str) -> (Home, SqliteStore) {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "reddington-held-{name}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let store = SqliteStore::open(dir.join("ledger.sqlite")).unwrap();
        (Home(dir), store)
    }

    /// Publishes `keeper`: a start and an HTTP step that keeps its response.
    pub(crate) fn publish(store: &mut SqliteStore) {
        let workflow = serde_json::from_value(json!({
            "schema_version": 29, "id": "keeper", "name": "Keeper",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "fetch", "kind": "http", "http": {
                    "method": "GET", "url": "https://files.example.com/report.pdf",
                    "response_file": {}}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}]
        }))
        .unwrap();
        store
            .publish(Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
    }

    /// Starts a run of `keeper` and leases its HTTP step to `worker`.
    pub(crate) fn leased(store: &mut SqliteStore, input: serde_json::Value, now: i64) -> Claim {
        let input = serde_json::from_value(input).unwrap();
        store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "keeper".into(),
                    input,
                    idempotency_key: None,
                    revision: None,
                },
                now,
            )
            .unwrap();
        assert!(tick(store, &PureExecutor, "worker", || now).unwrap());
        let claim = store.claim("worker", now).unwrap().unwrap();
        assert_eq!(claim.node.id, "fetch");
        claim
    }

    /// The files of every workspace: `(workspace, id)`.
    pub(crate) fn files(store: &SqliteStore) -> Vec<(String, String)> {
        let mut statement = store
            .connection
            .prepare("SELECT workspace_id, id FROM workspace_files ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    /// How many files have their bytes on disk, in every workspace.
    pub(crate) fn bytes_on_disk(store: &SqliteStore) -> usize {
        let Ok(workspaces) = std::fs::read_dir(&store.files_root) else {
            return 0;
        };
        workspaces
            .filter_map(|workspace| std::fs::read_dir(workspace.ok()?.path()).ok())
            .map(|files| files.count())
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{bytes_on_disk, files, leased, publish, store};
    use super::*;
    use crate::ports::ExecutionQueue;
    use serde_json::json;

    fn webhook() -> Hold {
        Hold {
            origin: Origin::Webhook,
            workflow_id: "keeper".into(),
            run_id: None,
            node_id: None,
        }
    }

    fn held(store: &mut SqliteStore, hold: &Hold) -> String {
        store
            .upload_held_file("default", "a.txt", Some("text/plain"), b"held", hold)
            .unwrap()
            .file
            .id
    }

    fn stamp(store: &SqliteStore, id: &str, at: i64) {
        store
            .connection
            .execute(
                "UPDATE file_receipts SET created_at=?2 WHERE file_id=?1",
                params![id, at],
            )
            .unwrap();
    }

    #[test]
    fn a_held_file_and_its_receipt_are_written_together() {
        let (_home, mut store) = store("together");
        let id = held(&mut store, &webhook());
        assert_eq!(files(&store), [("default".to_owned(), id.clone())]);
        assert_eq!(store.held_file_count().unwrap(), 1);
        // A file stored as any other is has no receipt.
        store
            .upload_workspace_file(Some("default"), "b.txt", None, b"plain")
            .unwrap();
        assert_eq!(store.held_file_count().unwrap(), 1);
        // A receipt that cannot be written leaves no file: not its row,
        // not its bytes.
        store
            .connection
            .execute_batch("DROP TABLE file_receipts")
            .unwrap();
        let refused = store.upload_held_file("default", "c.txt", None, b"lost", &webhook());
        assert!(refused.is_err());
        assert_eq!(files(&store).len(), 2);
        assert_eq!(bytes_on_disk(&store), 2);
    }

    #[test]
    fn a_file_no_run_took_is_deleted_after_the_grace_time_and_not_before() {
        let (_home, mut store) = store("orphan");
        publish(&mut store);
        let id = held(&mut store, &webhook());
        stamp(&store, &id, 1_000);
        // The server stopped here: nothing queued a run, nothing took the
        // file back. Within the grace time it is left alone.
        let early = store
            .recover_held_files(1_000 + GRACE_MS - 1, GRACE_MS)
            .unwrap();
        assert_eq!(early, Recovered::default());
        assert_eq!(files(&store).len(), 1);
        let late = store
            .recover_held_files(1_000 + GRACE_MS, GRACE_MS)
            .unwrap();
        assert_eq!(
            late,
            Recovered {
                kept: 0,
                removed: 1,
                failed: 0
            }
        );
        assert!(files(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
        assert_eq!(store.held_file_count().unwrap(), 0);
        // Nothing is left to do a second time.
        let again = store.recover_held_files(i64::MAX / 2, GRACE_MS).unwrap();
        assert_eq!(again, Recovered::default());
    }

    #[test]
    fn a_file_a_run_was_queued_with_stays_when_its_receipt_was_not_let_go() {
        let (_home, mut store) = store("queued");
        publish(&mut store);
        let id = held(&mut store, &webhook());
        let other = held(&mut store, &webhook());
        stamp(&store, &id, 1_000);
        stamp(&store, &other, 1_000);
        // The run was queued with the first file, and the server stopped
        // before the receipt was let go.
        leased(
            &mut store,
            json!({"file_id": id, "attachments": [{"file_id": id}]}),
            2_000,
        );
        let done = store
            .recover_held_files(1_000 + GRACE_MS, GRACE_MS)
            .unwrap();
        assert_eq!(
            done,
            Recovered {
                kept: 1,
                removed: 1,
                failed: 0
            }
        );
        assert_eq!(files(&store), [("default".to_owned(), id)]);
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_run_that_names_a_longer_id_does_not_hold_a_shorter_one() {
        let (_home, mut store) = store("prefix");
        publish(&mut store);
        let id = held(&mut store, &webhook());
        stamp(&store, &id, 1_000);
        leased(&mut store, json!({"file_id": format!("{id}7")}), 2_000);
        let done = store
            .recover_held_files(1_000 + GRACE_MS, GRACE_MS)
            .unwrap();
        assert_eq!(done.removed, 1);
        assert!(files(&store).is_empty());
    }

    #[test]
    fn a_kept_response_stays_only_if_its_step_finished_with_it() {
        let (_home, mut store) = store("step");
        publish(&mut store);
        let claim = leased(&mut store, json!({}), 2_000);
        let hold = Hold {
            origin: Origin::HttpResponse,
            workflow_id: "keeper".into(),
            run_id: Some(claim.run_id),
            node_id: Some("fetch".into()),
        };
        let kept = held(&mut store, &hold);
        let lost = held(&mut store, &hold);
        stamp(&store, &kept, 1_000);
        stamp(&store, &lost, 1_000);
        let mut output = claim.input.clone();
        output.insert("file_id".into(), json!(kept));
        store.finish(&claim, &output, 2_500).unwrap();
        let done = store
            .recover_held_files(1_000 + GRACE_MS, GRACE_MS)
            .unwrap();
        assert_eq!(
            done,
            Recovered {
                kept: 1,
                removed: 1,
                failed: 0
            }
        );
        assert_eq!(files(&store), [("default".to_owned(), kept)]);
    }

    #[test]
    fn only_a_file_that_still_has_its_receipt_is_taken_back() {
        let (_home, mut store) = store("taken");
        let held_id = held(&mut store, &webhook());
        let taken = held(&mut store, &webhook());
        let plain = store
            .upload_workspace_file(Some("default"), "b.txt", None, b"plain")
            .unwrap()
            .file
            .id;
        // A run took the second file: it is that run's now.
        assert_eq!(
            store
                .release_file_receipts(std::slice::from_ref(&taken))
                .unwrap(),
            1
        );
        let ids = [held_id, taken.clone(), plain.clone(), "file-0-0".to_owned()];
        assert_eq!(store.take_back_held_files("default", &ids), 0);
        let left: Vec<String> = files(&store).into_iter().map(|(_, id)| id).collect();
        assert_eq!(left.len(), 2);
        assert!(left.contains(&taken) && left.contains(&plain));
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_file_of_another_workspace_is_not_taken_back() {
        let (_home, mut store) = store("elsewhere");
        let id = held(&mut store, &webhook());
        assert_eq!(
            store.take_back_held_files("other", std::slice::from_ref(&id)),
            0
        );
        assert_eq!(files(&store).len(), 1);
        assert_eq!(store.held_file_count().unwrap(), 1);
    }

    #[test]
    fn the_table_is_made_on_a_database_that_has_none_and_the_version_stays() {
        let (home, store) = store("older");
        let version = |store: &SqliteStore| -> i64 {
            store
                .connection
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap()
        };
        let before = version(&store);
        store
            .connection
            .execute_batch("DROP TABLE file_receipts")
            .unwrap();
        drop(store);
        let store = SqliteStore::open(home.0.join("ledger.sqlite")).unwrap();
        assert_eq!(store.held_file_count().unwrap(), 0);
        assert_eq!(version(&store), before);
    }
}
