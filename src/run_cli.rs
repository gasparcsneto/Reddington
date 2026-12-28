//! Headless `reddington run --workflow ...` command.
//!
//! Runs one workflow through the same SQLite queue and worker loop the Studio
//! uses, prints the final run view as JSON and maps the run state to an exit
//! code. Secrets are never accepted on the command line: nodes keep resolving
//! credentials from `api_key_env` names at execution time.

use super::{Store, db, now_ms, watch_run_time, work};
use reddington::model::{Error, Payload, Publication, RunView, StartRun, Workflow};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::studio_workspaces::DEFAULT_WORKSPACE;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) const USAGE: &str = "usage: reddington run --workflow <FILE|ID> [--input JSON | --input-file PATH] [--attach FILE]... [--workspace ID] [--revision N] [--stop-after NODE] [--timeout SECONDS]";
pub(crate) const EXIT_SUCCEEDED: i32 = 0;
pub(crate) const EXIT_FAILED: i32 = 1;
pub(crate) const EXIT_TIMEOUT: i32 = 2;
pub(crate) const EXIT_WAITING_HUMAN: i32 = 3;
pub(crate) const EXIT_USAGE: i32 = 64;
const DEFAULT_TIMEOUT_SECONDS: u64 = 300;
const MAX_TIMEOUT_SECONDS: u64 = 86_400;
const MAX_DOCUMENT_BYTES: u64 = 2 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(40);
const MAX_ATTACHMENTS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Options {
    pub workflow: String,
    pub input: Payload,
    pub workspace: Option<String>,
    pub revision: Option<i64>,
    /// Run this node and what leads to it, and nothing after it.
    pub stop_after: Option<String>,
    pub timeout: Duration,
    /// Local files to put in the workspace File Vault and hand to the run as `input.attachments`.
    pub attachments: Vec<String>,
}

/// Reports an invocation or setup error without starting a run.
pub(crate) fn abort(error: &Error) -> ! {
    eprintln!("reddington run: {error}");
    std::process::exit(EXIT_USAGE)
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, Error> {
    let file = std::fs::File::open(path)
        .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| invalid(format!("cannot read {}: {error}", path.display())))?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(invalid(format!("{} exceeds 2 MiB", path.display())));
    }
    Ok(bytes)
}

fn parse_input(raw: &[u8]) -> Result<Payload, Error> {
    match serde_json::from_slice::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Object(payload)) => Ok(payload),
        _ => Err(invalid("run input must be a JSON object")),
    }
}

pub(crate) fn parse(arguments: &[String]) -> Result<Options, Error> {
    let mut workflow = None;
    let mut input = None;
    let mut workspace = None;
    let mut revision = None;
    let mut stop_after = None;
    let mut timeout = None;
    let mut attachments = Vec::new();
    let mut cursor = arguments.iter();
    while let Some(flag) = cursor.next() {
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (flag.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| cursor.next().cloned())
                .ok_or_else(|| invalid(format!("{name} requires a value\n{USAGE}")))
        };
        let duplicate = || invalid(format!("{name} was given more than once"));
        match name {
            "--workflow" | "-w" => {
                if workflow.replace(value()?).is_some() {
                    return Err(duplicate());
                }
            }
            "--input" | "-i" => {
                if input.replace(parse_input(value()?.as_bytes())?).is_some() {
                    return Err(invalid("give --input or --input-file only once"));
                }
            }
            "--input-file" => {
                let bytes = read_bounded(Path::new(&value()?))?;
                if input.replace(parse_input(&bytes)?).is_some() {
                    return Err(invalid("give --input or --input-file only once"));
                }
            }
            "--workspace" => {
                let id = reddington::studio_workspaces::resolve_workspace_id(Some(&value()?))?;
                if workspace.replace(id).is_some() {
                    return Err(duplicate());
                }
            }
            "--revision" => {
                let number = value()?
                    .parse::<i64>()
                    .ok()
                    .filter(|number| *number >= 1)
                    .ok_or_else(|| invalid("--revision must be a positive integer"))?;
                if revision.replace(number).is_some() {
                    return Err(duplicate());
                }
            }
            "--stop-after" => {
                let node = value()?;
                if !reddington::model::valid_id(&node) {
                    return Err(invalid("--stop-after takes the id of a node"));
                }
                if stop_after.replace(node).is_some() {
                    return Err(duplicate());
                }
            }
            "--attach" | "-a" => {
                let path = value()?;
                if path.is_empty() || attachments.contains(&path) {
                    return Err(invalid("--attach needs a file path, each given once"));
                }
                attachments.push(path);
                if attachments.len() > MAX_ATTACHMENTS {
                    return Err(invalid("at most 8 files can be attached"));
                }
            }
            "--timeout" => {
                let seconds = value()?
                    .parse::<u64>()
                    .ok()
                    .filter(|seconds| (1..=MAX_TIMEOUT_SECONDS).contains(seconds))
                    .ok_or_else(|| invalid("--timeout must be 1..=86400 seconds"))?;
                if timeout.replace(seconds).is_some() {
                    return Err(duplicate());
                }
            }
            _ => return Err(invalid(format!("unknown run option {name}\n{USAGE}"))),
        }
    }
    let workflow = workflow
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(format!("--workflow is required\n{USAGE}")))?;
    Ok(Options {
        workflow,
        input: input.unwrap_or_default(),
        workspace,
        revision,
        stop_after,
        timeout: Duration::from_secs(timeout.unwrap_or(DEFAULT_TIMEOUT_SECONDS)),
        attachments,
    })
}

/// Stores each attached file in the workspace File Vault and lists it under
/// `input.attachments`, where `media` nodes and multimodal models find it.
fn attach(
    store: &mut reddington::sqlite::SqliteStore,
    options: &Options,
    workflow_id: &str,
) -> Result<Payload, Error> {
    let mut input = options.input.clone();
    if options.attachments.is_empty() {
        return Ok(input);
    }
    let mut listed = match input.remove("attachments") {
        None => Vec::new(),
        Some(serde_json::Value::Array(items)) => items,
        Some(_) => return Err(invalid("input.attachments must be a list to use --attach")),
    };
    // The files go to the vault of the workspace the workflow lives in.
    let workspace = store.workflow_workspace_id(workflow_id)?;
    for path in &options.attachments {
        let path = Path::new(path);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid(format!("cannot attach {}: no file name", path.display())))?;
        let size = std::fs::metadata(path)
            .map_err(|error| invalid(format!("cannot attach {}: {error}", path.display())))?
            .len();
        if size > reddington::workspace_files::MAX_FILE_BYTES as u64 {
            return Err(invalid(format!(
                "cannot attach {}: larger than 10 MiB",
                path.display()
            )));
        }
        let bytes = std::fs::read(path)
            .map_err(|error| invalid(format!("cannot attach {}: {error}", path.display())))?;
        let stored = store
            .upload_workspace_file(Some(&workspace), name, None, &bytes)
            .map_err(|error| invalid(format!("cannot attach {}: {error}", path.display())))?;
        listed.push(
            serde_json::json!({ "file_id": stored.file.id, "filename": stored.file.filename }),
        );
    }
    input.insert("attachments".into(), serde_json::Value::Array(listed));
    Ok(input)
}

/// Accepts a bare workflow document, a `{"workflow": ...}` publication, or a
/// Studio export bundle that nests the document under `workflow`.
pub(crate) fn parse_document(raw: &[u8]) -> Result<Workflow, Error> {
    let mut value: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|error| invalid(format!("workflow file is not valid JSON: {error}")))?;
    if let Some(nested) = value
        .get_mut("workflow")
        .filter(|nested| nested.is_object())
    {
        value = nested.take();
    }
    serde_json::from_value(value)
        .map_err(|error| invalid(format!("workflow file is not a workflow document: {error}")))
}

pub(crate) fn exit_code(state: &str) -> Option<i32> {
    match state {
        "succeeded" => Some(EXIT_SUCCEEDED),
        "failed" | "dead_letter" | "cancelled" => Some(EXIT_FAILED),
        "waiting_human" => Some(EXIT_WAITING_HUMAN),
        _ => None,
    }
}

/// Publishes the file's document when it differs from the stored revision and
/// returns the workflow id to run. A plain id must already be stored.
fn resolve(
    store: &mut reddington::sqlite::SqliteStore,
    options: &Options,
) -> Result<String, Error> {
    let path = Path::new(&options.workflow);
    if !path.is_file() {
        if options.workspace.is_some() {
            return Err(invalid(
                "--workspace applies only when --workflow is a file",
            ));
        }
        let stored =
            WorkflowStore::revision(store, &options.workflow, options.revision).map_err(|_| {
                invalid(format!(
                    "{} is neither a workflow file nor a stored workflow id",
                    options.workflow
                ))
            })?;
        reject_authenticated_schema(&stored.workflow)?;
        return Ok(stored.workflow.id);
    }
    if options.revision.is_some() {
        return Err(invalid("--revision applies only to a stored workflow id"));
    }
    let workflow = parse_document(&read_bounded(path)?)?;
    reject_authenticated_schema(&workflow)?;
    let id = workflow.id.clone();
    let current = WorkflowStore::revision(store, &id, None).ok();
    if current
        .as_ref()
        .is_some_and(|stored| stored.workflow == workflow)
    {
        return Ok(id);
    }
    let first = current.is_none();
    store.publish(Publication {
        workflow,
        expected_revision: current.map(|stored| stored.revision),
        version_note: Some("Published by reddington run".into()),
    })?;
    if first {
        let workspace = options.workspace.as_deref().unwrap_or(DEFAULT_WORKSPACE);
        store.assign_workflow_workspace(&id, workspace)?;
    }
    Ok(id)
}

fn reject_authenticated_schema(workflow: &Workflow) -> Result<(), Error> {
    if workflow.schema_version == 2 {
        return Err(invalid(
            "workflow v2 requires operator authentication and cannot run headless",
        ));
    }
    Ok(())
}

pub(crate) async fn execute(
    store: Store,
    options: Options,
    worker_id: String,
) -> Result<i32, Error> {
    let timeout = options.timeout;
    let run_id = db(store.clone(), move |s| {
        let workflow_id = resolve(s, &options)?;
        let input = attach(s, &options, &workflow_id)?;
        let admission = s.submit(
            StartRun {
                stop_after: options.stop_after.clone(),
                workflow_id,
                input,
                idempotency_key: None,
                revision: options.revision,
            },
            now_ms(),
        )?;
        Ok(admission.run_id)
    })
    .await
    .map_err(|error| error.0)?;
    let worker = tokio::spawn(work(store.clone(), worker_id));
    let time_watch = tokio::spawn(watch_run_time(store.clone()));
    let deadline = Instant::now() + timeout;
    let (view, code): (RunView, i32) = loop {
        let view = db(store.clone(), move |s| s.run(run_id))
            .await
            .map_err(|error| error.0)?;
        if let Some(code) = exit_code(&view.state) {
            if code == EXIT_WAITING_HUMAN {
                eprintln!(
                    "run {run_id} is waiting for human input; answer it in the Studio Approvals Inbox"
                );
            }
            break (view, code);
        }
        if Instant::now() >= deadline {
            let view = db(store.clone(), move |s| s.cancel(run_id, now_ms()))
                .await
                .map_err(|error| error.0)?;
            eprintln!(
                "run {run_id} exceeded {} seconds and was cancelled",
                timeout.as_secs()
            );
            break (view, EXIT_TIMEOUT);
        }
        tokio::time::sleep(POLL).await;
    };
    worker.abort();
    time_watch.abort();
    let encoded = serde_json::to_string_pretty(&view)
        .map_err(|error| invalid(format!("cannot encode run view: {error}")))?;
    println!("{encoded}");
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn arguments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_every_option_in_both_spellings() {
        let options = parse(&arguments(&[
            "--workflow=demo",
            "--input",
            r#"{"topic":"rust"}"#,
            "--revision",
            "3",
            "--timeout=45",
        ]))
        .unwrap();
        assert_eq!(options.workflow, "demo");
        assert_eq!(options.input, *json!({"topic":"rust"}).as_object().unwrap());
        assert_eq!(options.revision, Some(3));
        assert_eq!(options.timeout, Duration::from_secs(45));
        assert_eq!(options.workspace, None);
        assert!(options.attachments.is_empty());
        let attached = parse(&arguments(&[
            "-w",
            "demo",
            "--attach",
            "a.pdf",
            "-a",
            "b.png",
            "--attach=c.txt",
        ]))
        .unwrap();
        assert_eq!(attached.attachments, ["a.pdf", "b.png", "c.txt"]);
        let defaults = parse(&arguments(&["-w", "demo"])).unwrap();
        assert!(defaults.input.is_empty());
        assert_eq!(defaults.timeout, Duration::from_secs(300));
    }

    #[test]
    fn rejects_malformed_invocations() {
        for bad in [
            &[][..],
            &["--workflow"],
            &["--workflow", "a", "--workflow", "b"],
            &["--workflow", "a", "--input", "[1]"],
            &["--workflow", "a", "--input", "{}", "--input", "{}"],
            &["--workflow", "a", "--timeout", "0"],
            &["--workflow", "a", "--timeout", "86401"],
            &["--workflow", "a", "--revision", "0"],
            &["--workflow", "a", "--workspace", "Bad Id!"],
            &["--workflow", "a", "--api-key", "x"],
            &["--workflow", "a", "--attach"],
            &["--workflow", "a", "--attach", "x.txt", "--attach", "x.txt"],
            &[
                "--workflow",
                "a",
                "-a",
                "1",
                "-a",
                "2",
                "-a",
                "3",
                "-a",
                "4",
                "-a",
                "5",
                "-a",
                "6",
                "-a",
                "7",
                "-a",
                "8",
                "-a",
                "9",
            ],
        ] {
            assert!(parse(&arguments(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn reads_bare_documents_publications_and_export_bundles() {
        let document = json!({
            "schema_version": 1, "id": "cli", "name": "CLI",
            "nodes": [{"id": "start", "kind": "manual"}], "edges": []
        });
        let bare = parse_document(document.to_string().as_bytes()).unwrap();
        let wrapped = parse_document(
            json!({"workflow": document, "expected_revision": null, "revision": 4})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(bare, wrapped);
        assert!(parse_document(b"{\"id\":1}").is_err());
        assert!(parse_document(b"not json").is_err());
    }

    #[test]
    fn maps_run_states_to_exit_codes() {
        assert_eq!(exit_code("succeeded"), Some(0));
        assert_eq!(exit_code("dead_letter"), Some(1));
        assert_eq!(exit_code("cancelled"), Some(1));
        assert_eq!(exit_code("waiting_human"), Some(3));
        assert_eq!(exit_code("queued"), None);
        assert_eq!(exit_code("running"), None);
    }
}
