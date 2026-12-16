use crate::model::{Error, NodeKind, Result, Workflow, valid_id};
use crate::sqlite::SqliteStore;
use crate::workflow_call;
use crate::workflow_expressions::IR_VERSION as MAX_IR;
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;

pub(crate) const SCHEMA_VERSION: i64 = 27;
pub const MAX_BUNDLE: usize = 2 * 1024 * 1024;
const MAX_DOCUMENT: usize = 512 * 1024;
const MAX_DOCUMENTS: usize = 16;
const MAX_DEPTH: usize = 96;
const MAX_REVISION: i64 = 9_007_199_254_740_991;
const FORMAT: &str = "reddington.workflow-bundle";

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_import_receipts (
    namespace TEXT PRIMARY KEY,
    checksum TEXT NOT NULL CHECK(length(checksum)=64),
    root_id TEXT NOT NULL REFERENCES workflows(id)
);
PRAGMA user_version=27;
";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub struct PublicationRef {
    pub id: String,
    pub revision: i64,
}

impl PublicationRef {
    fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) || !(1..=MAX_REVISION).contains(&self.revision) {
            return Err(Error::Invalid(
                "invalid portable publication reference".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    revision: i64,
    sha256: String,
    json: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    format: String,
    version: u32,
    root: PublicationRef,
    documents: Vec<Entry>,
}

#[derive(Debug, Serialize)]
pub struct ImportMapping {
    pub source: PublicationRef,
    pub target: PublicationRef,
}

#[derive(Debug, Serialize)]
pub struct ImportPlan {
    pub namespace: String,
    pub sha256: String,
    pub confirmation: String,
    pub root_id: String,
    pub publications: Vec<ImportMapping>,
}

#[derive(Debug, Serialize)]
pub struct ImportReceipt {
    pub plan: ImportPlan,
    pub reused: bool,
}

struct Document {
    raw: String,
    workflow: Workflow,
}

type Documents = BTreeMap<PublicationRef, Document>;

struct UniqueObject<'a>(BTreeMap<String, &'a RawValue>);

impl<'de> Deserialize<'de> for UniqueObject<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = UniqueObject<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object with distinct keys")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut fields = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, &'de RawValue>()? {
                    if fields.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate JSON key"));
                    }
                }
                Ok(UniqueObject(fields))
            }
        }
        deserializer.deserialize_map(ObjectVisitor)
    }
}

fn invalid_json(_: serde_json::Error) -> Error {
    Error::Invalid("invalid or duplicate JSON data in workflow bundle".into())
}

fn checked_json(raw: &str, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::Invalid(
            "workflow bundle JSON exceeds its nesting limit".into(),
        ));
    }
    match raw.as_bytes().first() {
        Some(b'{') => {
            let object: UniqueObject<'_> = serde_json::from_str(raw).map_err(invalid_json)?;
            for value in object.0.values() {
                checked_json(value.get(), depth + 1)?;
            }
        }
        Some(b'[') => {
            let values: Vec<&RawValue> = serde_json::from_str(raw).map_err(invalid_json)?;
            for value in values {
                checked_json(value.get(), depth + 1)?;
            }
        }
        Some(b'-' | b'0'..=b'9') => {
            let valid = if raw.bytes().any(|byte| matches!(byte, b'.' | b'e' | b'E')) {
                raw.parse::<f64>().is_ok_and(f64::is_finite)
            } else {
                raw.parse::<i64>().is_ok() || raw.parse::<u64>().is_ok()
            };
            if !valid {
                return Err(Error::Invalid(
                    "number is outside the portable JSON range".into(),
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn inspect(reference: &PublicationRef, raw: String) -> Result<Document> {
    if raw.len() > MAX_DOCUMENT {
        return Err(Error::Invalid(
            "publication exceeds the workflow bundle limit".into(),
        ));
    }
    let value: &RawValue = serde_json::from_str(&raw).map_err(invalid_json)?;
    checked_json(value.get(), 1)?;
    let workflow: Workflow = serde_json::from_str(&raw).map_err(invalid_json)?;
    if workflow.id != reference.id || !matches!(workflow.schema_version, 1 | 3..=MAX_IR) {
        return Err(Error::Invalid(
            "publication identity or IR is outside the pure bundle contract".into(),
        ));
    }
    workflow.validate_manual()?;
    Ok(Document { raw, workflow })
}

fn dependencies(workflow: &Workflow) -> impl Iterator<Item = PublicationRef> + '_ {
    workflow
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Call)
        .map(|node| PublicationRef {
            id: node.call_workflow.clone().expect("validated call target"),
            revision: node.call_revision.expect("validated call revision"),
        })
}

fn collect(
    reference: &PublicationRef,
    load: &mut impl FnMut(&PublicationRef) -> Result<String>,
    ancestry: &mut Vec<String>,
    documents: &mut Documents,
    parent_ir: u32,
) -> Result<usize> {
    reference.validate()?;
    if ancestry.len() > 4 || ancestry.contains(&reference.id) {
        return Err(Error::Invalid(
            "subworkflow branch exceeds depth or contains a recursive dependency".into(),
        ));
    }
    if !documents.contains_key(reference) {
        if documents.len() >= MAX_DOCUMENTS {
            return Err(Error::Invalid(
                "workflow bundle exceeds the publication limit".into(),
            ));
        }
        documents.insert(reference.clone(), inspect(reference, load(reference)?)?);
    }
    let workflow = &documents[reference].workflow;
    let version = workflow.schema_version;
    if !ancestry.is_empty() && !(5..=parent_ir).contains(&version) {
        return Err(Error::Invalid(
            "portable child requires a pure publication compatible with the parent IR".into(),
        ));
    }
    let children: Vec<_> = dependencies(workflow).collect();
    ancestry.push(reference.id.clone());
    let mut total = 1;
    for child in children {
        total += collect(&child, load, ancestry, documents, version)?;
        if total > MAX_DOCUMENTS {
            return Err(Error::Invalid(
                "workflow tree exceeds the portable capacity limit".into(),
            ));
        }
    }
    ancestry.pop();
    Ok(total)
}

fn unpack(bytes: &[u8]) -> Result<(PublicationRef, Documents)> {
    if bytes.is_empty() || bytes.len() > MAX_BUNDLE {
        return Err(Error::Invalid(
            "workflow bundle exceeds its byte limit".into(),
        ));
    }
    let envelope: &RawValue = serde_json::from_slice(bytes).map_err(invalid_json)?;
    checked_json(envelope.get(), 1)?;
    let bundle: Bundle = serde_json::from_slice(bytes).map_err(invalid_json)?;
    if bundle.format != FORMAT
        || bundle.version != 1
        || !(1..=MAX_DOCUMENTS).contains(&bundle.documents.len())
    {
        return Err(Error::Invalid(
            "unsupported workflow bundle format or version".into(),
        ));
    }
    let mut available = BTreeMap::new();
    for item in bundle.documents {
        let source = PublicationRef {
            id: item.id,
            revision: item.revision,
        };
        source.validate()?;
        if item.json.len() > MAX_DOCUMENT || sha(item.json.as_bytes()) != item.sha256 {
            return Err(Error::Invalid(
                "portable publication size or checksum differs".into(),
            ));
        }
        if available.insert(source, item.json).is_some() {
            return Err(Error::Invalid("duplicate portable publication".into()));
        }
    }
    let mut all = Documents::new();
    collect(
        &bundle.root,
        &mut |reference| {
            available
                .remove(reference)
                .ok_or_else(|| Error::Invalid("portable dependency is missing".into()))
        },
        &mut Vec::new(),
        &mut all,
        MAX_IR,
    )?;
    if !available.is_empty() {
        return Err(Error::Invalid(
            "workflow bundle includes unreachable publications".into(),
        ));
    }
    Ok((bundle.root, all))
}

fn rewrite(
    document: &Document,
    destination: &str,
    destinations: &BTreeMap<PublicationRef, String>,
) -> Result<String> {
    let mut root: BTreeMap<String, Box<RawValue>> =
        serde_json::from_str(&document.raw).map_err(invalid_json)?;
    root.insert(
        "id".into(),
        to_raw_value(destination).map_err(invalid_json)?,
    );
    if document.workflow.schema_version >= 7 {
        let mut nodes: Vec<Box<RawValue>> =
            serde_json::from_str(root["nodes"].get()).map_err(invalid_json)?;
        for (node, raw) in document.workflow.nodes.iter().zip(&mut nodes) {
            if node.kind != NodeKind::Call {
                continue;
            }
            let source = PublicationRef {
                id: node.call_workflow.clone().expect("validated call target"),
                revision: node.call_revision.expect("validated call revision"),
            };
            let mut revised: BTreeMap<String, Box<RawValue>> =
                serde_json::from_str(raw.get()).map_err(invalid_json)?;
            revised.insert(
                "workflow_id".into(),
                to_raw_value(&destinations[&source]).map_err(invalid_json)?,
            );
            revised.insert("revision".into(), to_raw_value(&1).map_err(invalid_json)?);
            *raw = to_raw_value(&revised).map_err(invalid_json)?;
        }
        root.insert("nodes".into(), to_raw_value(&nodes).map_err(invalid_json)?);
    }
    serde_json::to_string(&root).map_err(invalid_json)
}

fn prepare(bytes: &[u8], namespace: &str) -> Result<(ImportPlan, Documents)> {
    if !valid_id(namespace) || namespace.len() > 32 {
        return Err(Error::Invalid("invalid workflow import namespace".into()));
    }
    let (root, all) = unpack(bytes)?;
    let destinations: BTreeMap<_, _> = all
        .keys()
        .enumerate()
        .map(|(index, source)| (source.clone(), format!("{namespace}-{:02}", index + 1)))
        .collect();
    let sha256 = sha(bytes);
    let confirmation = sha(format!("{FORMAT}:v1:{namespace}:{sha256}").as_bytes());
    let plan = ImportPlan {
        namespace: namespace.to_owned(),
        sha256,
        confirmation,
        root_id: destinations[&root].clone(),
        publications: destinations
            .iter()
            .map(|(source, id)| ImportMapping {
                source: source.clone(),
                target: PublicationRef {
                    id: id.clone(),
                    revision: 1,
                },
            })
            .collect(),
    };
    let mut rewritten = Documents::new();
    for (source, document) in all {
        let target = PublicationRef {
            id: destinations[&source].clone(),
            revision: 1,
        };
        let raw = rewrite(&document, &target.id, &destinations)?;
        let checked = inspect(&target, raw)?;
        rewritten.insert(target, checked);
    }
    Ok((plan, rewritten))
}

fn occupied(connection: &Connection, plan: &ImportPlan, documents: &Documents) -> Result<bool> {
    let receipt: Option<(String, String)> = connection
        .query_row(
            "SELECT checksum,root_id FROM workflow_import_receipts WHERE namespace=?1",
            [&plan.namespace],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if receipt
        .as_ref()
        .is_some_and(|(checksum, root)| checksum != &plan.sha256 || root != &plan.root_id)
    {
        return Err(Error::Conflict(
            "namespace already contains another workflow import".into(),
        ));
    }
    for (target, document) in documents {
        if receipt.is_some() {
            let prior: Option<String> = connection
                .query_row(
                    "SELECT document FROM revisions WHERE workflow_id=?1 AND revision=1",
                    [&target.id],
                    |row| row.get(0),
                )
                .optional()?;
            if prior.as_deref() != Some(&document.raw) {
                return Err(Error::Conflict(
                    "previous workflow import checkpoint differs".into(),
                ));
            }
        } else {
            let existing: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflows WHERE id=?1)",
                [&target.id],
                |row| row.get(0),
            )?;
            if existing {
                return Err(Error::Conflict(
                    "destination workflow already exists".into(),
                ));
            }
        }
    }
    Ok(receipt.is_some())
}

impl SqliteStore {
    pub fn export_workflow_bundle(&self, root: PublicationRef) -> Result<Vec<u8>> {
        let tx = self.connection.unchecked_transaction()?;
        let mut all = Documents::new();
        collect(
            &root,
            &mut |reference| {
                tx.query_row(
                    "SELECT document FROM revisions WHERE workflow_id=?1 AND revision=?2",
                    params![reference.id, reference.revision],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(Error::NotFound)
            },
            &mut Vec::new(),
            &mut all,
            MAX_IR,
        )?;
        tx.commit()?;
        let bundle = Bundle {
            format: FORMAT.to_owned(),
            version: 1,
            root,
            documents: all
                .into_iter()
                .map(|(reference, doc)| Entry {
                    id: reference.id,
                    revision: reference.revision,
                    sha256: sha(doc.raw.as_bytes()),
                    json: doc.raw,
                })
                .collect(),
        };
        let bytes = serde_json::to_vec(&bundle).map_err(invalid_json)?;
        if bytes.len() > MAX_BUNDLE {
            return Err(Error::Invalid(
                "exported workflow bundle exceeds its byte limit".into(),
            ));
        }
        Ok(bytes)
    }

    pub fn preview_workflow_bundle(&self, bytes: &[u8], namespace: &str) -> Result<ImportPlan> {
        let (plan, docs) = prepare(bytes, namespace)?;
        let tx = self.connection.unchecked_transaction()?;
        occupied(&tx, &plan, &docs)?;
        tx.commit()?;
        Ok(plan)
    }

    pub fn import_workflow_bundle(
        &mut self,
        bytes: &[u8],
        namespace: &str,
        reviewed_confirmation: &str,
    ) -> Result<ImportReceipt> {
        let (plan, docs) = prepare(bytes, namespace)?;
        if reviewed_confirmation != plan.confirmation {
            return Err(Error::Conflict(
                "workflow bundle or namespace differs from the reviewed import".into(),
            ));
        }
        let tx = self.write()?;
        let reused = occupied(&tx, &plan, &docs)?;
        if !reused {
            for (reference, document) in &docs {
                tx.execute(
                    "INSERT INTO workflows(id,name,revision) VALUES(?1,?2,1)",
                    params![reference.id, document.workflow.name],
                )?;
                tx.execute("INSERT INTO revisions(workflow_id,revision,document,ir_version) VALUES(?1,1,?2,?3)",
                           params![reference.id,document.raw,document.workflow.schema_version])?;
            }
            for document in docs.values() {
                workflow_call::reservation(&tx, &document.workflow)?;
            }
            tx.execute(
                "INSERT INTO workflow_import_receipts VALUES(?1,?2,?3)",
                params![plan.namespace, plan.sha256, plan.root_id],
            )?;
        }
        tx.commit()?;
        Ok(ImportReceipt { plan, reused })
    }
}
