//! Operator-seeded Git repositories for ACP threads.
//! No remote or command comes from the web API. The setup runs as the sandbox
//! user, not as the supervisor; the supervisor never invokes Git on a resumed
//! repository whose contents the harness may have changed.
use crate::model::{Error, Result};
use crate::sandbox::{self, Level, Session};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub const SCHEMA_VERSION: i64 = 67;

const MAX_SETUP: Duration = Duration::from_secs(60);
const GIT: &str = "/usr/bin/git";
const DIRECTORY: &str = "project";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    pub bundle: String,
    pub commit: String,
}

impl Seed {
    pub fn validate(&self) -> std::result::Result<(), String> {
        let path = Path::new(&self.bundle);
        if !path.is_absolute()
            || self.bundle.len() > 1024
            || self.bundle.chars().any(char::is_control)
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || self.commit.len() != 40
            || !self
                .commit
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err("a repository seed needs an absolute local bundle path and a full lowercase Git SHA-1 commit".into());
        }
        Ok(())
    }
}

pub fn branch(key: &str) -> Result<String> {
    let suffix = key
        .strip_prefix("chat-")
        .filter(|suffix| suffix.len() == 16 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| Error::Invalid("invalid Git thread key".into()))?;
    Ok(format!("reddington-chat-{suffix}"))
}

fn quoted(part: &str) -> String {
    format!("'{}'", part.replace('\'', "'\\''"))
}

pub fn project(session: &Session) -> PathBuf {
    session.dir.join(DIRECTORY)
}

pub fn check_ready(session: &Session) -> Result<PathBuf> {
    if session.level == Level::None || session.uid.is_none() {
        return Err(Error::Invalid(
            "Git thread projects need user isolation".into(),
        ));
    }
    let project = project(session);
    for path in [&project, &project.join(".git")] {
        let meta = path.symlink_metadata().map_err(|_| {
            Error::Conflict(
                "the Git thread project is missing; remove the sandbox to start it again".into(),
            )
        })?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Error::Conflict("the Git thread project is not an independent directory; remove the sandbox to start it again".into()));
        }
        sandbox::owned(session, path)?;
    }
    Ok(project)
}

/// Only a root-owned, non-writable-by-sandbox-user path can serve as the
/// operator seed. Refuse symlink components and writable ancestors so the
/// file cannot turn into a different input while the unprivileged Git reads it.
#[cfg(unix)]
fn trusted_bundle(path: &Path) -> Result<u64> {
    use std::os::unix::fs::MetadataExt;
    let unavailable = || Error::Invalid("the operator's Git bundle is unavailable".into());
    if path.canonicalize().map_err(|_| unavailable())?.as_path() != path {
        return Err(Error::Invalid(
            "the operator's Git bundle path must be canonical".into(),
        ));
    }
    let meta = path.symlink_metadata().map_err(|_| unavailable())?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(Error::Invalid("the operator's Git bundle must be a root-owned regular file not writable by other users".into()));
    }
    for ancestor in path.ancestors().skip(1) {
        let meta = ancestor.symlink_metadata().map_err(|_| unavailable())?;
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(Error::Invalid(
                "the operator's Git bundle needs root-owned, non-writable ancestors".into(),
            ));
        }
    }
    Ok(meta.len())
}

#[cfg(not(unix))]
fn trusted_bundle(_path: &Path) -> Result<u64> {
    Err(Error::Invalid(
        "Git thread projects need Linux user isolation".into(),
    ))
}

/// The lock of the sandbox is held by the caller; it has recorded preparing
/// before invoking this function, and will record ready only after success.
pub async fn initialize(
    session: &Session,
    seed: &Seed,
    cancelled: impl Future<Output = ()> + Send,
) -> Result<PathBuf> {
    if session.level == Level::None || session.uid.is_none() {
        return Err(Error::Invalid(
            "Git thread projects need user isolation".into(),
        ));
    }
    seed.validate().map_err(Error::Invalid)?;
    if !Path::new(GIT).is_file() {
        return Err(Error::Invalid("Git is not installed on this server".into()));
    }
    let branch = branch(&session.key)?;
    let source = Path::new(&seed.bundle);
    // The operator is responsible for the contents and read access of the
    // bundle. Accept only a real file, never a URL, directory or symlink.
    if trusted_bundle(source)? > sandbox::settings().max_bytes {
        return Err(Error::Invalid(
            "the operator's Git bundle exceeds the sandbox disk allowance".into(),
        ));
    }
    // Never repair or overwrite an existing directory. A failed setup is
    // deliberately left for the operator's explicit sandbox removal.
    if project(session).symlink_metadata().is_ok() {
        return Err(Error::Conflict(
            "the Git thread project already exists; remove the sandbox before preparing it".into(),
        ));
    }
    let script = format!(
        "set -eu; umask 077; mkdir project; cd project; \
         {GIT} init --quiet --template=; \
         {GIT} -c core.hooksPath=/dev/null -c protocol.allow=never -c protocol.file.allow=always fetch --quiet --no-tags --no-recurse-submodules {} HEAD; \
         test \"$({GIT} rev-parse --verify FETCH_HEAD)\" = {}; \
         test \"$({GIT} cat-file -t FETCH_HEAD)\" = commit; \
         {GIT} -c core.hooksPath=/dev/null switch --quiet --create {} {}; \
         rm -f .git/FETCH_HEAD",
        quoted(&seed.bundle),
        quoted(&seed.commit),
        quoted(&branch),
        quoted(&seed.commit)
    );
    let (program, args) = sandbox::command_line(session, &script, 60);
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&session.dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &session.dir)
        .env("LANG", "C")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|_| Error::Invalid("the Git project setup could not start".into()))?;
    let group = child.id();
    let result = tokio::select! {
        result = tokio::time::timeout(MAX_SETUP, child.wait()) => Some(result),
        _ = cancelled => None,
    };
    // A completed wait has already reaped the leader. Only a still-running
    // setup needs group termination; the caller checks the entire sandbox UID.
    if !matches!(&result, Some(Ok(Ok(_)))) {
        let _ = child.start_kill();
        if let Some(group) = group {
            let _ = Command::new("/bin/kill")
                .args(["-s", "KILL", "--", &format!("-{group}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        let _ = child.wait().await;
    }
    if !matches!(result, Some(Ok(Ok(status))) if status.success()) {
        return Err(Error::Invalid("the Git project setup failed or timed out; inspect the operator bundle and remove the sandbox before retrying".into()));
    }
    check_ready(session)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectState {
    pub harness_id: String,
    pub commit: String,
    pub ready: bool,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_git_projects(
            session_key TEXT PRIMARY KEY REFERENCES agent_sandboxes(session_key) ON DELETE CASCADE,
            harness_id TEXT NOT NULL,
            commit_sha TEXT NOT NULL CHECK(length(commit_sha)=40),
            ready INTEGER NOT NULL DEFAULT 0 CHECK(ready IN (0,1))
         ) STRICT;",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

impl SqliteStore {
    pub fn chat_git_project(&self, key: &str) -> Result<Option<ProjectState>> {
        Ok(self
            .connection
            .query_row(
                "SELECT harness_id,commit_sha,ready FROM chat_git_projects WHERE session_key=?1",
                [key],
                |row| {
                    Ok(ProjectState {
                        harness_id: row.get(0)?,
                        commit: row.get(1)?,
                        ready: row.get::<_, i64>(2)? != 0,
                    })
                },
            )
            .optional()?)
    }

    pub fn start_chat_git_project(&mut self, key: &str, harness: &str, seed: &Seed) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO chat_git_projects(session_key,harness_id,commit_sha) VALUES(?1,?2,?3)",
            params![key, harness, seed.commit],
        )?;
        // A Git seed changes the cwd; an ACP session recorded before setup
        // cannot be resumed in a different project.
        tx.execute(
            "UPDATE chat_harness_sessions SET acp_session_id=NULL WHERE session_id=?1",
            [key],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish_chat_git_project(&mut self, key: &str) -> Result<()> {
        if self.connection.execute(
            "UPDATE chat_git_projects SET ready=1 WHERE session_key=?1 AND ready=0",
            [key],
        )? != 1
        {
            return Err(Error::Conflict(
                "the Git thread project preparation state changed".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seed_names_only_a_local_bundle_and_full_commit() {
        let seed = Seed {
            bundle: "/srv/approved/seed.bundle".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
        };
        assert!(seed.validate().is_ok());
        for bundle in [
            "relative.bundle",
            "https://example.test/repo",
            "/srv/../seed",
            "/srv/new\nline",
        ] {
            assert!(
                Seed {
                    bundle: bundle.into(),
                    ..seed.clone()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Seed {
                commit: "HEAD".into(),
                ..seed.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            serde_json::from_value::<Seed>(serde_json::json!({
                "bundle": seed.bundle, "commit": seed.commit, "command": "git"
            }))
            .is_err()
        );
        assert_eq!(
            branch("chat-0123456789abcdef").unwrap(),
            "reddington-chat-0123456789abcdef"
        );
        assert!(branch("chat-../../src").is_err());
    }

    #[test]
    fn no_git_project_runs_without_a_distinct_sandbox_user() {
        let shared = Session::shared(Path::new("/tmp"));
        assert!(check_ready(&shared).is_err());
    }

    #[test]
    fn deleting_a_sandbox_cascades_its_git_preparation() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; CREATE TABLE agent_sandboxes(session_key TEXT PRIMARY KEY);"
        ).unwrap();
        let tx = connection.transaction().unwrap();
        migrate(&tx).unwrap();
        migrate(&tx).unwrap();
        tx.commit().unwrap();
        connection
            .execute(
                "INSERT INTO agent_sandboxes VALUES('chat-0123456789abcdef')",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO chat_git_projects(session_key,harness_id,commit_sha) VALUES(?1,?2,?3)",
                params![
                    "chat-0123456789abcdef",
                    "coder",
                    "0123456789abcdef0123456789abcdef01234567"
                ],
            )
            .unwrap();
        connection
            .execute("DELETE FROM agent_sandboxes", [])
            .unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM chat_git_projects", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }
}
