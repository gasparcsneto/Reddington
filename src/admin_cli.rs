//! `reddington export`, `reddington import` and `reddington audit`.
//!
//! The Studio's own workflow export, import and audit log, from a shell and
//! without the HTTP server: for keeping workflows in version control, moving
//! them between instances and reading the log from a script. They open the
//! same SQLite file the server uses and go through the same checks: a bundle
//! that holds raw secret material is neither written out nor taken in.

use crate::run_cli::{parse_document, read_bounded};
use reddington::model::{Error, valid_id};
use reddington::ports::WorkflowStore;
use reddington::sqlite::SqliteStore;
use reddington::studio_audit::{AuditQuery, events_to_csv};
use reddington::studio_workspaces::resolve_workspace_id;
use reddington::workflow_resilience::{Imported, check_import};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) const USAGE: &str = "usage:
  reddington export <WORKFLOW_ID> [--revision N] [--out FILE]
  reddington export --all [--workspace ID] --out DIR
  reddington import <FILE>... [--workspace ID] [--replace]
  reddington audit [--workspace ID] [--entity TYPE] [--action ACTION] [--actor ID] [--search TEXT] [--limit N] [--format json|csv]";
pub(crate) const EXIT_OK: i32 = 0;
/// Some of the work was refused or failed; what was done is in the output.
pub(crate) const EXIT_INCOMPLETE: i32 = 1;
pub(crate) const EXIT_USAGE: i32 = 64;
const MAX_FILES: usize = 256;
const IMPORT_NOTE: &str = "Imported by reddington import";
/// Who the audit log names for what these commands write.
const ACTOR: (&str, &str) = ("cli", "local");

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    ExportOne {
        workflow: String,
        revision: Option<i64>,
        out: Option<PathBuf>,
    },
    ExportAll {
        workspace: Option<String>,
        out: PathBuf,
    },
    Import {
        files: Vec<PathBuf>,
        workspace: Option<String>,
        replace: bool,
    },
    Audit {
        query: Query,
        csv: bool,
    },
}

/// `AuditQuery`, comparable in tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Query {
    pub workspace: Option<String>,
    pub entity: Option<String>,
    pub action: Option<String>,
    pub actor: Option<String>,
    pub search: Option<String>,
    pub limit: Option<usize>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// Reports an invocation error without touching the store.
pub(crate) fn abort(command: &str, error: &Error) -> ! {
    eprintln!("reddington {command}: {error}\n{USAGE}");
    std::process::exit(EXIT_USAGE)
}

/// Reports why the command did nothing: a request the store refuses is a
/// usage error, anything else a failure.
pub(crate) fn fail(command: &str, error: &Error) -> ! {
    eprintln!("reddington {command}: {error}");
    std::process::exit(match error {
        Error::Invalid(_) | Error::NotFound | Error::Conflict(_) => EXIT_USAGE,
        _ => EXIT_INCOMPLETE,
    })
}

/// The words after the command, split into what stands alone and the flags.
struct Words {
    bare: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

/// `valued` names the flags that take a value; any other `--word` is a switch.
fn words(arguments: &[String], valued: &[&str], switches: &[&str]) -> Result<Words, Error> {
    let mut bare = Vec::new();
    let mut flags: Vec<(String, Option<String>)> = Vec::new();
    let mut cursor = arguments.iter();
    while let Some(word) = cursor.next() {
        if !word.starts_with("--") {
            bare.push(word.clone());
            continue;
        }
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (word.as_str(), None),
        };
        if flags.iter().any(|(seen, _)| seen == name) {
            return Err(invalid(format!("{name} was given more than once")));
        }
        if valued.contains(&name) {
            let value = inline
                .or_else(|| cursor.next().cloned())
                .ok_or_else(|| invalid(format!("{name} requires a value")))?;
            flags.push((name.to_owned(), Some(value)));
        } else if switches.contains(&name) {
            if inline.is_some() {
                return Err(invalid(format!("{name} takes no value")));
            }
            flags.push((name.to_owned(), None));
        } else {
            return Err(invalid(format!("unknown option {name}")));
        }
    }
    Ok(Words { bare, flags })
}

impl Words {
    fn value(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(seen, _)| seen == name)
            .and_then(|(_, value)| value.as_deref())
    }

    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(seen, _)| seen == name)
    }

    fn workspace(&self) -> Result<Option<String>, Error> {
        self.value("--workspace")
            .map(|id| resolve_workspace_id(Some(id)))
            .transpose()
    }
}

fn positive(raw: &str, name: &str) -> Result<i64, Error> {
    raw.parse::<i64>()
        .ok()
        .filter(|number| *number >= 1)
        .ok_or_else(|| invalid(format!("{name} must be a positive integer")))
}

pub(crate) fn parse(command: &str, arguments: &[String]) -> Result<Command, Error> {
    match command {
        "export" => {
            let given = words(
                arguments,
                &["--revision", "--out", "--workspace"],
                &["--all"],
            )?;
            let out = given.value("--out").map(PathBuf::from);
            if given.has("--all") {
                if !given.bare.is_empty() || given.has("--revision") {
                    return Err(invalid("--all takes no workflow id and no --revision"));
                }
                let out = out.ok_or_else(|| invalid("--all requires --out DIR"))?;
                return Ok(Command::ExportAll {
                    workspace: given.workspace()?,
                    out,
                });
            }
            if given.has("--workspace") {
                return Err(invalid("--workspace applies only with --all"));
            }
            let [workflow] = given.bare.as_slice() else {
                return Err(invalid("give one workflow id, or --all"));
            };
            if !valid_id(workflow) {
                return Err(invalid("invalid workflow id"));
            }
            Ok(Command::ExportOne {
                workflow: workflow.clone(),
                revision: given
                    .value("--revision")
                    .map(|raw| positive(raw, "--revision"))
                    .transpose()?,
                out,
            })
        }
        "import" => {
            let given = words(arguments, &["--workspace"], &["--replace"])?;
            if given.bare.is_empty() {
                return Err(invalid("give at least one workflow file"));
            }
            if given.bare.len() > MAX_FILES {
                return Err(invalid(format!("at most {MAX_FILES} files at a time")));
            }
            Ok(Command::Import {
                files: given.bare.iter().map(PathBuf::from).collect(),
                workspace: given.workspace()?,
                replace: given.has("--replace"),
            })
        }
        "audit" => {
            let given = words(
                arguments,
                &[
                    "--workspace",
                    "--entity",
                    "--action",
                    "--actor",
                    "--search",
                    "--limit",
                    "--format",
                ],
                &[],
            )?;
            if !given.bare.is_empty() {
                return Err(invalid(format!("unexpected word {}", given.bare[0])));
            }
            let csv = match given.value("--format") {
                None | Some("json") => false,
                Some("csv") => true,
                Some(_) => return Err(invalid("--format is json or csv")),
            };
            let text = |name: &str| given.value(name).map(str::to_owned);
            Ok(Command::Audit {
                query: Query {
                    workspace: given.workspace()?,
                    entity: text("--entity"),
                    action: text("--action"),
                    actor: text("--actor"),
                    search: text("--search"),
                    limit: given
                        .value("--limit")
                        .map(|raw| positive(raw, "--limit").map(|number| number as usize))
                        .transpose()?,
                },
                csv,
            })
        }
        _ => Err(invalid("unknown command")),
    }
}

/// Writes the whole text or leaves what was there: a file in the same folder, then a rename.
fn write_whole(path: &Path, text: &str) -> Result<(), Error> {
    let failed =
        |error: std::io::Error| invalid(format!("cannot write {}: {error}", path.display()));
    if path.is_dir() {
        return Err(invalid(format!("{} is a folder", path.display())));
    }
    let name = path
        .file_name()
        .ok_or_else(|| invalid(format!("{} is not a file name", path.display())))?;
    let mut partial = name.to_owned();
    partial.push(format!(".part-{}", std::process::id()));
    let partial = path.with_file_name(partial);
    std::fs::write(&partial, text).map_err(failed)?;
    std::fs::rename(&partial, path).map_err(|error| {
        let _ = std::fs::remove_file(&partial);
        failed(error)
    })
}

fn bundle_text(
    store: &SqliteStore,
    id: &str,
    revision: Option<i64>,
) -> Result<(String, i64), Error> {
    let bundle = store
        .export_workflow(id, revision)
        .map_err(|error| match error {
            Error::NotFound => invalid(format!("no workflow {id} (or no such revision)")),
            other => other,
        })?;
    let number = bundle.revision.unwrap_or_default();
    let mut text = serde_json::to_string_pretty(&bundle)
        .map_err(|_| Error::Storage("workflow bundle could not be written".into()))?;
    text.push('\n');
    Ok((text, number))
}

fn export_all(
    store: &SqliteStore,
    workspace: Option<&str>,
    out: &Path,
) -> Result<(Value, i32), Error> {
    let listed = match workspace {
        Some(id) => store
            .workflows_in_workspace(id)
            .map_err(|error| match error {
                Error::NotFound => invalid(format!("no workspace {id}")),
                other => other,
            })?,
        None => WorkflowStore::workflows(store)?,
    };
    std::fs::create_dir_all(out)
        .map_err(|error| invalid(format!("cannot create {}: {error}", out.display())))?;
    let mut exported = Vec::new();
    let mut refused = Vec::new();
    for summary in listed {
        let file = out.join(format!("{}.json", summary.id));
        match bundle_text(store, &summary.id, None).and_then(|(text, revision)| {
            write_whole(&file, &text)?;
            Ok(revision)
        }) {
            Ok(revision) => exported.push(json!({
                "id": summary.id, "revision": revision, "file": file.display().to_string(),
            })),
            Err(error) => refused.push(json!({"id": summary.id, "error": error.to_string()})),
        }
    }
    let code = if refused.is_empty() {
        EXIT_OK
    } else {
        EXIT_INCOMPLETE
    };
    Ok((json!({"exported": exported, "refused": refused}), code))
}

fn import(
    store: &mut SqliteStore,
    files: &[PathBuf],
    workspace: Option<&str>,
    replace: bool,
) -> Result<(Value, i32), Error> {
    // Every file is read and checked before anything is written.
    let mut documents = Vec::new();
    for file in files {
        let named = |error: Error| invalid(format!("{}: {error}", file.display()));
        let workflow = parse_document(&read_bounded(file)?).map_err(named)?;
        check_import(&workflow).map_err(named)?;
        if replace
            && documents
                .iter()
                .any(|(_, seen): &(&PathBuf, reddington::model::Workflow)| seen.id == workflow.id)
        {
            return Err(invalid(format!(
                "{}: workflow {} is in more than one file; with --replace one would overwrite the other",
                file.display(),
                workflow.id
            )));
        }
        documents.push((file, workflow));
    }
    if let Some(id) = workspace {
        store.require_workspace(id).map_err(|error| match error {
            Error::NotFound => invalid(format!("no workspace {id}")),
            other => other,
        })?;
    }
    let mut imported = Vec::new();
    for (file, workflow) in documents {
        let done = store
            .import_document(workflow, replace, IMPORT_NOTE)
            .and_then(|done| {
                let (revision, status, renamed_from) = match &done {
                    Imported::Created {
                        revision,
                        renamed_from,
                    } => (revision, "created", renamed_from.clone()),
                    Imported::Updated(revision) => (revision, "updated", None),
                    Imported::Unchanged(revision) => (revision, "unchanged", None),
                };
                if status != "unchanged" {
                    // A new workflow goes to the workspace asked for; an existing one stays where it is.
                    crate::home_publication(store, revision, workspace.unwrap_or("default"))?;
                }
                let mut entry = json!({
                    "file": file.display().to_string(),
                    "id": revision.workflow.id,
                    "revision": revision.revision,
                    "status": status,
                    "workspace": store.workspace_for_workflow(&revision.workflow.id)?,
                });
                if let Some(asked) = renamed_from {
                    entry["renamed_from"] = json!(asked);
                }
                Ok(entry)
            });
        match done {
            Ok(entry) => imported.push(entry),
            Err(error) => {
                // What was written before this file stays written, and is listed.
                let failed =
                    json!({"file": file.display().to_string(), "error": error.to_string()});
                return Ok((
                    json!({"imported": imported, "failed": failed}),
                    EXIT_INCOMPLETE,
                ));
            }
        }
    }
    Ok((json!({"imported": imported}), EXIT_OK))
}

fn print(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into())
    );
}

/// Runs the command against the open store and returns the exit code.
pub(crate) fn execute(store: &mut SqliteStore, command: Command) -> Result<i32, Error> {
    match command {
        Command::ExportOne {
            workflow,
            revision,
            out,
        } => {
            let (text, number) = bundle_text(store, &workflow, revision)?;
            match out {
                None => print!("{text}"),
                Some(path) => {
                    write_whole(&path, &text)?;
                    print(&json!({"exported": [{
                        "id": workflow, "revision": number, "file": path.display().to_string(),
                    }], "refused": []}));
                }
            }
            Ok(EXIT_OK)
        }
        Command::ExportAll { workspace, out } => {
            let (report, code) = export_all(store, workspace.as_deref(), &out)?;
            print(&report);
            Ok(code)
        }
        Command::Import {
            files,
            workspace,
            replace,
        } => {
            store.set_audit_actor(Some((ACTOR.0.to_owned(), ACTOR.1.to_owned())));
            let done = import(store, &files, workspace.as_deref(), replace);
            store.set_audit_actor(None);
            let (report, code) = done?;
            print(&report);
            Ok(code)
        }
        Command::Audit { query, csv } => {
            let events = store.list_audit_events(&AuditQuery {
                workspace_id: query.workspace,
                entity_type: query.entity,
                action: query.action,
                q: query.search,
                actor: query.actor,
                limit: query.limit,
            })?;
            if csv {
                print!("{}", events_to_csv(&events));
            } else {
                print(&serde_json::to_value(&events).unwrap_or(Value::Null));
            }
            Ok(EXIT_OK)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn refused(command: &str, words: &[&str]) -> String {
        parse(command, &args(words)).unwrap_err().to_string()
    }

    #[test]
    fn export_reads_one_workflow_or_all() {
        assert_eq!(
            parse(
                "export",
                &args(&["daily", "--revision=3", "--out", "d.json"])
            )
            .unwrap(),
            Command::ExportOne {
                workflow: "daily".into(),
                revision: Some(3),
                out: Some("d.json".into())
            }
        );
        assert_eq!(
            parse(
                "export",
                &args(&["--all", "--out", "dir", "--workspace", "ops"])
            )
            .unwrap(),
            Command::ExportAll {
                workspace: Some("ops".into()),
                out: "dir".into()
            }
        );
        assert!(refused("export", &[]).contains("one workflow id, or --all"));
        assert!(refused("export", &["a", "b"]).contains("one workflow id"));
        assert!(refused("export", &["../etc"]).contains("invalid workflow id"));
        assert!(refused("export", &["--all"]).contains("--all requires --out DIR"));
        assert!(refused("export", &["--all", "--out", "d", "daily"]).contains("no workflow id"));
        assert!(refused("export", &["daily", "--workspace", "ops"]).contains("only with --all"));
        assert!(refused("export", &["daily", "--revision", "0"]).contains("positive integer"));
        assert!(refused("export", &["daily", "--out"]).contains("requires a value"));
        assert!(
            refused("export", &["daily", "--out", "a", "--out", "b"]).contains("more than once")
        );
        assert!(refused("export", &["daily", "--force"]).contains("unknown option --force"));
    }

    #[test]
    fn import_takes_files_and_two_options() {
        assert_eq!(
            parse(
                "import",
                &args(&["a.json", "--replace", "b.json", "--workspace=ops"])
            )
            .unwrap(),
            Command::Import {
                files: vec!["a.json".into(), "b.json".into()],
                workspace: Some("ops".into()),
                replace: true,
            }
        );
        assert!(refused("import", &["--replace"]).contains("at least one workflow file"));
        assert!(refused("import", &["a.json", "--replace=yes"]).contains("takes no value"));
        assert!(
            refused("import", &["a.json", "--workspace", "not a workspace"]).contains("workspace")
        );
        let many = vec!["f.json"; MAX_FILES + 1];
        assert!(refused("import", &many).contains("at most 256 files"));
    }

    #[test]
    fn audit_takes_filters_and_a_format() {
        let Command::Audit { query, csv } = parse(
            "audit",
            &args(&[
                "--entity",
                "workflow",
                "--action=update",
                "--actor",
                "cli",
                "--search",
                "daily run",
                "--limit",
                "5",
                "--format",
                "csv",
            ]),
        )
        .unwrap() else {
            panic!("not an audit command")
        };
        assert!(csv);
        assert_eq!(
            query,
            Query {
                workspace: None,
                entity: Some("workflow".into()),
                action: Some("update".into()),
                actor: Some("cli".into()),
                search: Some("daily run".into()),
                limit: Some(5),
            }
        );
        assert_eq!(
            parse("audit", &[]).unwrap(),
            Command::Audit {
                query: Query::default(),
                csv: false
            }
        );
        assert!(refused("audit", &["--format", "xml"]).contains("json or csv"));
        assert!(refused("audit", &["--limit", "many"]).contains("positive integer"));
        assert!(refused("audit", &["workflow"]).contains("unexpected word workflow"));
    }

    #[test]
    fn a_file_is_replaced_whole_and_a_folder_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("reddington-admin-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("flow.json");
        write_whole(&file, "first\n").unwrap();
        write_whole(&file, "second\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "second\n");
        // Nothing of the writing is left beside it.
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["flow.json"]);
        assert!(
            write_whole(&dir, "x")
                .unwrap_err()
                .to_string()
                .contains("is a folder")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
