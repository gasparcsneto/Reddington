//! Workspace-scoped local knowledge base with paragraph chunking and BM25 search.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::{DEFAULT_WORKSPACE, resolve_workspace_id};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA_VERSION: i64 = 38;
const _: () = assert!(SCHEMA_VERSION > crate::workspace_vars::SCHEMA_VERSION);
pub const MAX_DOCUMENTS: i64 = 256;
pub const MAX_CHUNKS_PER_DOCUMENT: usize = 128;
pub const DEFAULT_TOP_K: usize = 5;
pub const MAX_TOP_K: usize = 16;
const MAX_TITLE: usize = 160;
const MAX_CONTENT: usize = 48_000;
const MAX_TAGS: usize = 16;
const MAX_TAG: usize = 32;
const MAX_QUERY: usize = 512;
const MAX_SNIPPET: usize = 280;
const MAX_CONTEXT: usize = 12_000;
const CHUNK_TARGET: usize = 720;
const CHUNK_MIN: usize = 600;
const CHUNK_MAX: usize = 800;
const CHUNK_OVERLAP: usize = 120;
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS knowledge_documents (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    title TEXT NOT NULL,
    source_type TEXT NOT NULL,
    content TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    chunk_count INTEGER NOT NULL CHECK(chunk_count >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS knowledge_documents_workspace
    ON knowledge_documents(workspace_id, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS knowledge_chunks (
    id TEXT PRIMARY KEY,
    document_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    chunk_index INTEGER NOT NULL CHECK(chunk_index >= 0),
    content TEXT NOT NULL,
    token_estimate INTEGER NOT NULL CHECK(token_estimate >= 0),
    UNIQUE(document_id, chunk_index),
    FOREIGN KEY (document_id) REFERENCES knowledge_documents(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS knowledge_chunks_workspace
    ON knowledge_chunks(workspace_id, document_id, chunk_index);
PRAGMA user_version=38;
";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentDraft {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeDocument {
    pub id: String,
    pub workspace_id: String,
    pub title: String,
    pub source_type: String,
    pub content: String,
    pub tags: Vec<String>,
    pub chunk_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub query: String,
    #[serde(default)]
    pub top_k: Option<usize>,
    #[serde(default)]
    pub tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KnowledgeHit {
    pub score: f64,
    pub document_id: String,
    pub document_title: String,
    pub chunk_id: String,
    pub chunk_index: i64,
    pub snippet: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub count: usize,
    pub chunks: Vec<KnowledgeHit>,
    pub context_text: String,
}

const DOCUMENT_SELECT: &str = "SELECT id,workspace_id,title,source_type,content,tags_json,chunk_count,created_at,updated_at FROM knowledge_documents";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    ensure_fts(tx)?;
    Ok(())
}

fn ensure_fts(connection: &Connection) -> Result<bool> {
    match connection.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_chunks_fts USING fts5(
            chunk_id UNINDEXED,
            document_id UNINDEXED,
            workspace_id UNINDEXED,
            content
        );",
    ) {
        Ok(()) => Ok(true),
        Err(_) => Ok(false),
    }
}

fn fts_enabled(connection: &Connection) -> bool {
    connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='knowledge_chunks_fts'",
            [],
            |_| Ok(()),
        )
        .optional()
        .ok()
        .flatten()
        .is_some()
}

fn row_document(row: &Row<'_>) -> rusqlite::Result<KnowledgeDocument> {
    let tags_json: String = row.get(5)?;
    Ok(KnowledgeDocument {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        title: row.get(2)?,
        source_type: row.get(3)?,
        content: row.get(4)?,
        tags: decode(&tags_json).unwrap_or_default(),
        chunk_count: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn valid_source_type(value: &str) -> bool {
    matches!(
        value,
        "paste" | "upload" | "markdown" | "text" | "workflow" | "manual"
    )
}

fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_TAG
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn normalize_tags(tags: &[String]) -> Result<Vec<String>> {
    if tags.len() > MAX_TAGS {
        return Err(Error::Invalid("too many knowledge tags".into()));
    }
    let mut unique = BTreeSet::new();
    for tag in tags {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !valid_tag(trimmed) {
            return Err(Error::Invalid(
                "knowledge tags must be 1 to 32 letters, digits, hyphens, or underscores".into(),
            ));
        }
        unique.insert(trimmed.to_ascii_lowercase());
    }
    Ok(unique.into_iter().collect())
}

/// Replaces what looks like a credential, and what a label announces as one:
/// the word after `Bearer`, and the rest of a line that starts an
/// `Authorization:` header. What comes out never counts as secret material,
/// so a workspace that holds it can still be exported.
pub fn redact_secrets(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut announced = false;
    let mut rest_of_line = false;
    for token in text.split_inclusive(|ch: char| ch.is_whitespace()) {
        let word = token.trim_end();
        let gap = &token[word.len()..];
        if word.is_empty() {
            rest_of_line &= !gap.contains('\n');
            output.push_str(gap);
            continue;
        }
        let lowered = word.to_ascii_lowercase();
        let label = lowered.contains("authorization:");
        let scheme = word.ends_with("Bearer");
        let secret = announced
            || rest_of_line
            || label
            || scheme
            || contains_secret_material(word)
            || lowered.starts_with("sk-")
            || lowered.starts_with("ghp_");
        announced = scheme;
        rest_of_line = (rest_of_line || label) && !gap.contains('\n');
        output.push_str(if secret { "[redacted]" } else { word });
        output.push_str(gap);
    }
    output
}

fn slug_id(title: &str, now: i64) -> String {
    let mut slug: String = title
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    slug = slug.trim_matches('-').chars().take(40).collect();
    if slug.is_empty() {
        slug = "doc".into();
    }
    format!("{slug}-{now}")
        .chars()
        .take(64)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned()
}

pub fn chunk_text(content: &str) -> Vec<String> {
    let normalized = content.replace("\r\n", "\n");
    let paragraphs: Vec<&str> = normalized
        .split("\n\n")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let mut chunks = Vec::new();
    let mut current = String::new();
    for paragraph in paragraphs {
        if paragraph.len() > CHUNK_MAX {
            if !current.is_empty() {
                chunks.push(current.clone());
                current.clear();
            }
            chunks.extend(sliding_windows(paragraph));
            continue;
        }
        if current.is_empty() {
            current.push_str(paragraph);
            continue;
        }
        if current.len() + 2 + paragraph.len() <= CHUNK_MAX {
            current.push_str("\n\n");
            current.push_str(paragraph);
            if current.len() >= CHUNK_TARGET {
                chunks.push(current.clone());
                current = overlap_tail(&current);
            }
        } else {
            chunks.push(current.clone());
            current = overlap_tail(&current);
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(paragraph);
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    if chunks.is_empty() && !normalized.trim().is_empty() {
        chunks.extend(sliding_windows(normalized.trim()));
    }
    chunks.truncate(MAX_CHUNKS_PER_DOCUMENT);
    chunks
}

fn sliding_windows(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = (start + CHUNK_TARGET).min(chars.len());
        if end < chars.len() {
            let search_from = (start + CHUNK_MIN).min(end);
            if let Some(split) = chars[search_from..end]
                .iter()
                .rposition(|ch| ch.is_whitespace())
            {
                end = search_from + split + 1;
            }
        }
        let window: String = chars[start..end].iter().collect();
        let trimmed = window.trim();
        if !trimmed.is_empty() {
            windows.push(trimmed.to_owned());
        }
        if end >= chars.len() {
            break;
        }
        start = end.saturating_sub(CHUNK_OVERLAP).max(start + 1);
        if windows.len() >= MAX_CHUNKS_PER_DOCUMENT {
            break;
        }
    }
    windows
}

fn overlap_tail(text: &str) -> String {
    if text.len() <= CHUNK_OVERLAP {
        return text.to_owned();
    }
    // A byte offset can land inside a character: move on to where the next one starts.
    let mut start = text.len().saturating_sub(CHUNK_OVERLAP);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let slice = &text[start..];
    slice
        .char_indices()
        .find(|(_, ch)| ch.is_whitespace())
        .map(|(index, _)| slice[index..].trim().to_owned())
        .unwrap_or_else(|| slice.trim().to_owned())
}

fn tokenize(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| token.len() >= 2)
        .map(|token| token.to_ascii_lowercase())
        .collect()
}

fn token_estimate(text: &str) -> i64 {
    tokenize(text).len() as i64
}

fn snippet_for(content: &str, query: &str) -> String {
    let lowered = content.to_ascii_lowercase();
    let needle = tokenize(query).into_iter().next().unwrap_or_default();
    let start = if needle.is_empty() {
        0
    } else {
        lowered.find(&needle).unwrap_or(0).saturating_sub(40)
    };
    let slice: String = content.chars().skip(start).take(MAX_SNIPPET).collect();
    if start > 0 {
        format!("…{slice}")
    } else {
        slice
    }
}

fn fts_query(query: &str) -> String {
    tokenize(query)
        .into_iter()
        .map(|token| format!("\"{}\"", token.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn bm25_scores(query: &str, documents: &[(String, String)]) -> BTreeMap<String, f64> {
    let query_tokens = tokenize(query);
    let mut scores = BTreeMap::new();
    if query_tokens.is_empty() || documents.is_empty() {
        return scores;
    }
    let mut doc_tokens: Vec<(String, Vec<String>)> = documents
        .iter()
        .map(|(id, content)| (id.clone(), tokenize(content)))
        .collect();
    let avgdl = doc_tokens
        .iter()
        .map(|(_, tokens)| tokens.len() as f64)
        .sum::<f64>()
        / doc_tokens.len() as f64;
    let n = doc_tokens.len() as f64;
    let mut df: BTreeMap<String, f64> = BTreeMap::new();
    for token in query_tokens.iter().collect::<BTreeSet<_>>() {
        let count = doc_tokens
            .iter()
            .filter(|(_, tokens)| tokens.iter().any(|item| item == token))
            .count() as f64;
        df.insert(token.clone(), count);
    }
    for (id, tokens) in doc_tokens.drain(..) {
        if tokens.is_empty() {
            continue;
        }
        let mut tf: BTreeMap<&str, f64> = BTreeMap::new();
        for token in &tokens {
            *tf.entry(token.as_str()).or_insert(0.0) += 1.0;
        }
        let dl = tokens.len() as f64;
        let mut score = 0.0;
        for token in &query_tokens {
            let freq = *tf.get(token.as_str()).unwrap_or(&0.0);
            if freq == 0.0 {
                continue;
            }
            let doc_freq = *df.get(token).unwrap_or(&0.0);
            let idf = ((n - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            let denom = freq + BM25_K1 * (1.0 - BM25_B + BM25_B * dl / avgdl.max(1.0));
            score += idf * (freq * (BM25_K1 + 1.0)) / denom;
        }
        if score > 0.0 {
            scores.insert(id, score);
        }
    }
    scores
}

fn insert_chunks(
    connection: &Connection,
    document_id: &str,
    workspace_id: &str,
    chunks: &[String],
) -> Result<()> {
    connection.execute(
        "DELETE FROM knowledge_chunks WHERE document_id=?1",
        [document_id],
    )?;
    if fts_enabled(connection) {
        let _ = connection.execute(
            "DELETE FROM knowledge_chunks_fts WHERE document_id=?1",
            [document_id],
        );
    }
    for (index, content) in chunks.iter().enumerate() {
        let chunk_id = format!("{document_id}-{index}");
        connection.execute(
            "INSERT INTO knowledge_chunks(id,document_id,workspace_id,chunk_index,content,token_estimate)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                chunk_id,
                document_id,
                workspace_id,
                index as i64,
                content,
                token_estimate(content)
            ],
        )?;
        if fts_enabled(connection) {
            connection.execute(
                "INSERT INTO knowledge_chunks_fts(chunk_id,document_id,workspace_id,content)
                 VALUES(?1,?2,?3,?4)",
                params![chunk_id, document_id, workspace_id, content],
            )?;
        }
    }
    Ok(())
}

fn load_search_corpus(
    connection: &Connection,
    workspace_id: &str,
    tag: Option<&str>,
) -> Result<Vec<(KnowledgeHit, String)>> {
    let mut statement = connection.prepare(
        "SELECT c.id,c.document_id,c.chunk_index,c.content,d.title,d.tags_json
         FROM knowledge_chunks c
         JOIN knowledge_documents d ON d.id=c.document_id
         WHERE c.workspace_id=?1
         ORDER BY d.updated_at DESC, c.chunk_index ASC",
    )?;
    let rows = statement.query_map([workspace_id], |row| {
        let tags_json: String = row.get(5)?;
        Ok((
            KnowledgeHit {
                score: 0.0,
                document_id: row.get(1)?,
                document_title: row.get(4)?,
                chunk_id: row.get(0)?,
                chunk_index: row.get(2)?,
                snippet: String::new(),
                tags: decode(&tags_json).unwrap_or_default(),
            },
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut items = Vec::new();
    for row in rows {
        let (hit, content) = row?;
        if tag.is_some_and(|wanted| !hit.tags.iter().any(|item| item == wanted)) {
            continue;
        }
        items.push((hit, content));
    }
    Ok(items)
}

pub fn search_on(
    connection: &Connection,
    workspace_id: &str,
    query: &str,
    top_k: usize,
    tag: Option<&str>,
) -> Result<SearchResponse> {
    if !valid_text(query, MAX_QUERY, false) {
        return Err(Error::Invalid(
            "knowledge query is empty or too large".into(),
        ));
    }
    if contains_secret_material(query) {
        return Err(Error::Invalid(
            "knowledge query cannot include secret material".into(),
        ));
    }
    let top_k = top_k.clamp(1, MAX_TOP_K);
    let tag = tag
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase());
    if tag.as_deref().is_some_and(|value| !valid_tag(value)) {
        return Err(Error::Invalid("invalid knowledge tag filter".into()));
    }
    let corpus = load_search_corpus(connection, workspace_id, tag.as_deref())?;
    let mut ranked: Vec<KnowledgeHit> = Vec::new();
    if fts_enabled(connection) {
        let match_query = fts_query(query);
        if !match_query.is_empty() {
            let mut statement = connection.prepare(
                "SELECT chunk_id, bm25(knowledge_chunks_fts)
                 FROM knowledge_chunks_fts
                 WHERE knowledge_chunks_fts MATCH ?1 AND workspace_id=?2
                 ORDER BY bm25(knowledge_chunks_fts) ASC
                 LIMIT 64",
            )?;
            let rows = statement.query_map(params![match_query, workspace_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            });
            if let Ok(rows) = rows {
                let scores: BTreeMap<String, f64> = rows
                    .filter_map(|row| row.ok())
                    .map(|(id, rank)| (id, (-rank).max(0.0001)))
                    .collect();
                for (mut hit, content) in corpus.iter().cloned() {
                    if let Some(score) = scores.get(&hit.chunk_id) {
                        hit.score = (*score * 1_000_000.0).round() / 1_000_000.0;
                        hit.snippet = snippet_for(&content, query);
                        ranked.push(hit);
                    }
                }
            }
        }
    }
    if ranked.is_empty() {
        let docs: Vec<(String, String)> = corpus
            .iter()
            .map(|(hit, content)| (hit.chunk_id.clone(), content.clone()))
            .collect();
        let scores = bm25_scores(query, &docs);
        for (mut hit, content) in corpus {
            if let Some(score) = scores.get(&hit.chunk_id) {
                hit.score = (*score * 1_000_000.0).round() / 1_000_000.0;
                hit.snippet = snippet_for(&content, query);
                ranked.push(hit);
            }
        }
    }
    ranked.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.document_id.cmp(&right.document_id))
            .then_with(|| left.chunk_index.cmp(&right.chunk_index))
    });
    ranked.truncate(top_k);
    let mut context = String::new();
    for hit in &ranked {
        let block = format!(
            "[{} · score {:.3}]\n{}\n\n",
            hit.document_title, hit.score, hit.snippet
        );
        if context.len() + block.len() > MAX_CONTEXT {
            break;
        }
        context.push_str(&block);
    }
    Ok(SearchResponse {
        query: query.to_owned(),
        count: ranked.len(),
        chunks: ranked,
        context_text: context.trim().to_owned(),
    })
}

impl SqliteStore {
    pub fn list_knowledge_documents(&self, workspace_id: &str) -> Result<Vec<KnowledgeDocument>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(&format!(
            "{DOCUMENT_SELECT} WHERE workspace_id=?1 ORDER BY updated_at DESC, id"
        ))?;
        let rows = statement.query_map([&workspace_id], row_document)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn knowledge_document(&self, id: &str, workspace_id: &str) -> Result<KnowledgeDocument> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid knowledge document id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{DOCUMENT_SELECT} WHERE id=?1 AND workspace_id=?2"),
                params![id, workspace_id],
                row_document,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn ingest_knowledge_document(
        &mut self,
        draft: DocumentDraft,
        now: i64,
    ) -> Result<KnowledgeDocument> {
        let workspace_id = resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let (source_type, tags) = draft.checked()?;
        let redacted = redact_secrets(&draft.content);
        if contains_secret_material(&draft.title) {
            return Err(Error::Invalid(
                "knowledge title cannot include secret material".into(),
            ));
        }
        let chunks = chunk_text(&redacted);
        if chunks.is_empty() {
            return Err(Error::Invalid(
                "knowledge content produced no chunks".into(),
            ));
        }
        let id = match draft.id.as_deref() {
            Some(value) if valid_id(value) => value.to_owned(),
            Some(_) => return Err(Error::Invalid("invalid knowledge document id".into())),
            None => slug_id(&draft.title, now),
        };
        if !valid_id(&id) {
            return Err(Error::Invalid("invalid knowledge document id".into()));
        }
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM knowledge_documents WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        let exists: Option<String> = self
            .connection
            .query_row(
                "SELECT workspace_id FROM knowledge_documents WHERE id=?1",
                [&id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.as_deref().is_some_and(|owner| owner != workspace_id) {
            return Err(Error::Conflict(
                "knowledge document id belongs to another workspace".into(),
            ));
        }
        if exists.is_none() && count >= MAX_DOCUMENTS {
            return Err(Error::Invalid(
                "workspace knowledge document limit reached".into(),
            ));
        }
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO knowledge_documents(
                id,workspace_id,title,source_type,content,tags_json,chunk_count,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)
             ON CONFLICT(id) DO UPDATE SET
                title=excluded.title,
                source_type=excluded.source_type,
                content=excluded.content,
                tags_json=excluded.tags_json,
                chunk_count=excluded.chunk_count,
                updated_at=excluded.updated_at
             WHERE knowledge_documents.workspace_id=excluded.workspace_id",
            params![
                id,
                workspace_id,
                draft.title.trim(),
                source_type,
                redacted,
                encode(&tags)?,
                chunks.len() as i64,
                now
            ],
        )?;
        insert_chunks(&tx, &id, &workspace_id, &chunks)?;
        tx.commit()?;
        self.knowledge_document(&id, &workspace_id)
    }

    pub fn delete_knowledge_document(&mut self, id: &str, workspace_id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid knowledge document id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let tx = self.write()?;
        if fts_enabled(&tx) {
            let _ = tx.execute(
                "DELETE FROM knowledge_chunks_fts WHERE document_id=?1 AND workspace_id=?2",
                params![id, workspace_id],
            );
        }
        tx.execute(
            "DELETE FROM knowledge_chunks WHERE document_id=?1 AND workspace_id=?2",
            params![id, workspace_id],
        )?;
        let deleted = tx.execute(
            "DELETE FROM knowledge_documents WHERE id=?1 AND workspace_id=?2",
            params![id, workspace_id],
        )?;
        tx.commit()?;
        if deleted == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub fn search_knowledge(
        &self,
        workspace_id: &str,
        query: &str,
        top_k: Option<usize>,
        tag: Option<&str>,
    ) -> Result<SearchResponse> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        search_on(
            &self.connection,
            &workspace_id,
            query,
            top_k.unwrap_or(DEFAULT_TOP_K),
            tag,
        )
    }

    pub fn knowledge_workspace_for_run(&self, run_id: i64) -> Result<String> {
        let workflow_id: String = self.connection.query_row(
            "SELECT workflow_id FROM runs WHERE id=?1",
            [run_id],
            |row| row.get(0),
        )?;
        Ok(self
            .workflow_workspace_id(&workflow_id)
            .unwrap_or_else(|_| DEFAULT_WORKSPACE.to_owned()))
    }
}

pub fn search_on_tx(
    tx: &Transaction<'_>,
    workspace_id: &str,
    query: &str,
    top_k: usize,
    tag: Option<&str>,
) -> Result<SearchResponse> {
    search_on(tx, workspace_id, query, top_k, tag)
}

pub fn workspace_for_run_tx(tx: &Transaction<'_>, run: i64) -> Result<String> {
    let workflow_id: String =
        tx.query_row("SELECT workflow_id FROM runs WHERE id=?1", [run], |row| {
            row.get(0)
        })?;
    let workspace: Option<String> = tx
        .query_row(
            "SELECT workspace_id FROM workflows WHERE id=?1",
            [&workflow_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(workspace.unwrap_or_else(|| DEFAULT_WORKSPACE.to_owned()))
}

impl DocumentDraft {
    /// What ingesting would refuse, without writing anything: the source
    /// type and tags as they would be stored. An import checks every
    /// document with this before it replaces any.
    pub fn checked(&self) -> Result<(String, Vec<String>)> {
        if !valid_text(&self.title, MAX_TITLE, false) {
            return Err(Error::Invalid(
                "knowledge title must contain 1 to 160 bytes".into(),
            ));
        }
        if self.content.trim().is_empty() || self.content.len() > MAX_CONTENT {
            return Err(Error::Invalid(
                "knowledge content must contain 1 to 48000 bytes".into(),
            ));
        }
        let source_type = self
            .source_type
            .as_deref()
            .unwrap_or("paste")
            .trim()
            .to_ascii_lowercase();
        if !valid_source_type(&source_type) {
            return Err(Error::Invalid("invalid knowledge source_type".into()));
        }
        Ok((source_type, normalize_tags(&self.tags)?))
    }
}

pub fn preview_document(title: &str, content: &str, tags: &[String]) -> Result<Value> {
    let redacted = redact_secrets(content);
    let chunks = chunk_text(&redacted);
    Ok(serde_json::json!({
        "title": title,
        "chunk_count": chunks.len(),
        "preview": chunks.first().cloned().unwrap_or_default(),
        "tags": tags,
        "redacted": redacted != content,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunking_prefers_paragraphs_and_overlap() {
        let paragraph = "Reddington knowledge bases keep workspace notes searchable. ".repeat(20);
        let content = format!("{paragraph}\n\n{paragraph}\n\nShort closer.");
        let chunks = chunk_text(&content);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|chunk| chunk.len() <= CHUNK_MAX + 40));
    }

    #[test]
    fn a_chunk_boundary_inside_a_character_does_not_panic() {
        // 721 bytes: the overlap would start at byte 601, the second byte of the accent.
        let first = format!("{}\u{e9}{}", "a".repeat(600), "b".repeat(119));
        let content = format!("{first}\n\n{}", "c".repeat(100));
        let chunks = chunk_text(&content);
        assert_eq!(chunks.len(), 2);
        assert!(chunks[1].ends_with(&"c".repeat(100)));
        let accents = "\u{e7}\u{e3}o ".repeat(400);
        assert!(!chunk_text(&format!("{accents}\n\n{accents}")).is_empty());
    }

    #[test]
    fn redaction_takes_the_value_a_label_announces() {
        for (text, gone) in [
            (
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abc",
                "eyJhbGciOiJIUzI1NiJ9.abc",
            ),
            (
                "authorization: Basic dXNlcjpwYXNz\nnext line stays",
                "dXNlcjpwYXNz",
            ),
            ("send it as Bearer abc123def456 please", "abc123def456"),
            ("url?api_key=abcdef&x=1 and more", "abcdef"),
        ] {
            let redacted = redact_secrets(text);
            assert!(!redacted.contains(gone), "{redacted}");
            assert!(!contains_secret_material(&redacted), "{redacted}");
        }
        assert!(
            redact_secrets("authorization: Basic abc\nnext line stays")
                .ends_with("\nnext line stays")
        );
        assert_eq!(
            redact_secrets("a risk-free  task-1\tstays"),
            "a risk-free  task-1\tstays"
        );
    }

    #[test]
    fn redacts_secret_tokens_on_ingest() {
        let redacted = redact_secrets("token sk-live-secret-value and normal text");
        assert!(!redacted.contains("sk-live-secret-value"));
        assert!(redacted.contains("[redacted]"));
        assert!(redacted.contains("normal text"));
    }

    #[test]
    fn bm25_ranks_matching_chunks_first() {
        let docs = vec![
            (
                "a".into(),
                "canvas nodes and workflow edges for studio graphs".into(),
            ),
            (
                "b".into(),
                "retrieval augmented generation uses knowledge chunks".into(),
            ),
        ];
        let scores = bm25_scores("knowledge retrieval", &docs);
        assert!(scores["b"] > scores.get("a").copied().unwrap_or(0.0));
    }
}
