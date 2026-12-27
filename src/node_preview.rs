//! Roll back SQL-only inspector previews, including mutations made before an error.
use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;

impl SqliteStore {
    /// Only use for operations confined to this connection, with no external
    /// side effects or nested transaction. The immediate transaction also
    /// excludes concurrent writers from independent worker connections.
    pub(crate) fn preview_node<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if !self.connection.is_autocommit() {
            return Err(Error::Conflict(
                "cannot preview a node inside another transaction".into(),
            ));
        }
        self.connection.execute_batch("BEGIN IMMEDIATE")?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(self)));
        let rolled_back = self.connection.execute_batch("ROLLBACK");
        match result {
            Ok(result) => {
                rolled_back?;
                result
            }
            Err(panic) => {
                // Preserve the existing panic recovery path. The rollback was
                // attempted before releasing the shared store lock.
                std::panic::resume_unwind(panic)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_rolls_back_success_and_error() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        store
            .connection
            .execute_batch("CREATE TABLE preview_probe(value TEXT)")
            .unwrap();
        let success = store
            .preview_node(|store| {
                store
                    .connection
                    .execute("INSERT INTO preview_probe VALUES ('success')", [])?;
                Ok(7)
            })
            .unwrap();
        assert_eq!(success, 7);
        let failure: Result<()> = store.preview_node(|store| {
            store
                .connection
                .execute("INSERT INTO preview_probe VALUES ('failure')", [])?;
            Err(Error::Invalid("example".into()))
        });
        assert!(failure.is_err());
        assert!(store.connection.is_autocommit());
        let count: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM preview_probe", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
