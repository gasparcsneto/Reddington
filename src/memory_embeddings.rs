//! Derived index over private profile notes. Callers must validate live profile authorization.
use crate::agent::RecalledMemory;
use crate::model::{Error, Result, valid_id};
use crate::sqlite::{SqliteStore, encode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 14;
pub(crate) const SCHEMA: &str = "
CREATE TABLE memory_embedding_models (
    profile TEXT PRIMARY KEY NOT NULL,
    fingerprint TEXT NOT NULL CHECK(length(fingerprint)=64),
    generation TEXT NOT NULL DEFAULT(lower(hex(randomblob(16)))) CHECK(length(generation)=32),
    dimension INTEGER NOT NULL CHECK(typeof(dimension)='integer' AND dimension BETWEEN 1 AND 1024)
);
CREATE TABLE memory_embedding_jobs (
    profile TEXT NOT NULL REFERENCES memory_embedding_models(profile) ON DELETE CASCADE,
    key TEXT NOT NULL,
    revision TEXT NOT NULL,
    generation TEXT NOT NULL,
    attempt INTEGER NOT NULL CHECK(attempt BETWEEN 1 AND 3),
    ready_ms INTEGER NOT NULL,
    terminal INTEGER NOT NULL DEFAULT 0 CHECK(terminal IN (0,1)),
    lease TEXT,
    lease_until INTEGER,
    embedding BLOB,
    PRIMARY KEY (profile,key),
    FOREIGN KEY (profile,key) REFERENCES memory_note_revisions(profile,key) ON DELETE CASCADE,
    CHECK((lease IS NULL)=(lease_until IS NULL)),
    CHECK(embedding IS NULL OR (lease IS NULL AND typeof(embedding)='blob'
          AND length(embedding) BETWEEN 4 AND 4096 AND length(embedding)%4=0))
);
CREATE TRIGGER invalidate_memory_embedding AFTER UPDATE OF revision ON memory_note_revisions BEGIN
    DELETE FROM memory_embedding_jobs WHERE profile=OLD.profile AND key=OLD.key;
END;
PRAGMA user_version=14;
";

const MAX_DIMENSION: usize = 1024;
const MAX_RESULTS: usize = 16;
const MAX_ATTEMPTS: u32 = 3;
const LEASE_MS: i64 = 30_000;
const RETRY_DELAY_MS: i64 = 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEmbeddingModel {
    profile: String,
    fingerprint: String,
    generation: String,
    dimension: usize,
}

impl MemoryEmbeddingModel {
    pub fn profile(&self) -> &str {
        &self.profile
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn dimension(&self) -> usize {
        self.dimension
    }
}

pub struct MemoryEmbeddingLease {
    model: MemoryEmbeddingModel,
    key: String,
    revision: String,
    token: String,
    text: String,
    attempt: u32,
}

impl MemoryEmbeddingLease {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryIndexState {
    Ready,
    Indexing,
}

#[derive(Debug, Serialize)]
pub struct MemorySemanticPage {
    pub index_state: MemoryIndexState,
    pub items: Vec<RecalledMemory>,
}

fn model(connection: &Connection, profile: &str) -> Result<Option<MemoryEmbeddingModel>> {
    Ok(connection
        .query_row(
            "SELECT fingerprint,generation,dimension FROM memory_embedding_models WHERE profile=?1",
            [profile],
            |row| {
                Ok(MemoryEmbeddingModel {
                    profile: profile.to_owned(),
                    fingerprint: row.get(0)?,
                    generation: row.get(1)?,
                    dimension: row.get(2)?,
                })
            },
        )
        .optional()?)
}

fn require_model(connection: &Connection, captured: &MemoryEmbeddingModel) -> Result<()> {
    if model(connection, &captured.profile)?.as_ref() != Some(captured) {
        return Err(Error::Conflict("memory embedding model changed".into()));
    }
    Ok(())
}

fn validate_profile(profile: &str) -> Result<()> {
    if !valid_id(profile) {
        return Err(Error::Invalid("invalid memory embedding profile".into()));
    }
    Ok(())
}

fn normalized(values: &[f32], dimension: usize) -> Result<Vec<f32>> {
    if values.len() != dimension || values.iter().any(|value| !value.is_finite()) {
        return Err(Error::Invalid("invalid memory embedding".into()));
    }
    let norm = values
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm == 0.0 {
        return Err(Error::Invalid("invalid memory embedding".into()));
    }
    Ok(values
        .iter()
        .map(|value| (f64::from(*value) / norm) as f32)
        .collect())
}

fn similarity(query: &[f32], blob: &[u8]) -> Result<f64> {
    let (components, remainder) = blob.as_chunks::<4>();
    if !remainder.is_empty() || components.len() != query.len() {
        return Err(Error::Storage("invalid stored memory embedding".into()));
    }
    let score = query
        .iter()
        .zip(components)
        .map(|(component, bytes)| f64::from(*component) * f64::from(f32::from_le_bytes(*bytes)))
        .sum::<f64>();
    if !score.is_finite() {
        return Err(Error::Storage("invalid stored memory embedding".into()));
    }
    Ok(score)
}

fn validate_model(fingerprint: &str, dimension: usize) -> Result<()> {
    if fingerprint.len() != 64
        || !fingerprint
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || !(1..=MAX_DIMENSION).contains(&dimension)
    {
        return Err(Error::Invalid("invalid memory embedding model".into()));
    }
    Ok(())
}

fn configure_model(
    connection: &Connection,
    profile: &str,
    fingerprint: &str,
    dimension: usize,
    rebuild: bool,
) -> Result<MemoryEmbeddingModel> {
    validate_profile(profile)?;
    if let Some(current) = model(connection, profile)?
        && !rebuild
        && current.fingerprint == fingerprint
        && current.dimension == dimension
    {
        return Ok(current);
    }
    connection.execute(
        "DELETE FROM memory_embedding_models WHERE profile=?1",
        [profile],
    )?;
    let generation = connection.query_row(
        "INSERT INTO memory_embedding_models(profile,fingerprint,dimension) VALUES(?1,?2,?3)
         RETURNING generation",
        params![profile, fingerprint, dimension],
        |row| row.get(0),
    )?;
    Ok(MemoryEmbeddingModel {
        profile: profile.to_owned(),
        fingerprint: fingerprint.to_owned(),
        generation,
        dimension,
    })
}

impl SqliteStore {
    /// Opt in a profile to a qualified model. Repeating the same configuration preserves progress.
    pub fn configure_memory_embeddings(
        &mut self,
        profile: &str,
        fingerprint: &str,
        dimension: usize,
        rebuild: bool,
    ) -> Result<MemoryEmbeddingModel> {
        validate_model(fingerprint, dimension)?;
        let tx = self.write()?;
        let configured = configure_model(&tx, profile, fingerprint, dimension, rebuild)?;
        tx.commit()?;
        Ok(configured)
    }

    pub(crate) fn configure_memory_embedding_profiles(
        &mut self,
        profiles: &BTreeSet<String>,
        fingerprint: &str,
        dimension: usize,
    ) -> Result<Vec<MemoryEmbeddingModel>> {
        validate_model(fingerprint, dimension)?;
        let tx = self.write()?;
        let configured = profiles
            .iter()
            .map(|profile| configure_model(&tx, profile, fingerprint, dimension, false))
            .collect::<Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(configured)
    }

    pub fn retain_memory_embedding_profiles(&mut self, profiles: &BTreeSet<String>) -> Result<()> {
        self.connection.execute(
            "DELETE FROM memory_embedding_models WHERE profile NOT IN (SELECT value FROM json_each(?1))",
            [encode(profiles)?],
        )?;
        Ok(())
    }

    pub fn disable_memory_embeddings(&mut self, profile: &str) -> Result<()> {
        validate_profile(profile)?;
        self.connection.execute(
            "DELETE FROM memory_embedding_models WHERE profile=?1",
            [profile],
        )?;
        Ok(())
    }

    pub fn memory_embedding_model(&self, profile: &str) -> Result<Option<MemoryEmbeddingModel>> {
        validate_profile(profile)?;
        model(&self.connection, profile)
    }

    /// Reserve a single eligible revision. Generate its embedding after the transaction commits.
    pub fn claim_memory_embedding(
        &mut self,
        model: &MemoryEmbeddingModel,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<Option<MemoryEmbeddingLease>> {
        let tx = self.write()?;
        require_model(&tx, model)?;
        let now = clock()?;
        let candidate = tx
            .query_row(
                "SELECT n.key,r.revision,n.value
                 FROM profile_memory n JOIN memory_note_revisions r USING(profile,key)
                 LEFT JOIN memory_embedding_jobs j USING(profile,key)
                 WHERE n.profile=?1 AND (n.expires_ms IS NULL OR n.expires_ms>?2)
                   AND (j.key IS NULL OR (j.embedding IS NULL AND j.terminal=0 AND j.attempt<?3
                                          AND COALESCE(j.lease_until,j.ready_ms)<=?2))
                 ORDER BY n.key LIMIT 1",
                params![model.profile, now, MAX_ATTEMPTS],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((key, revision, text)) = candidate else {
            return Ok(None);
        };
        let deadline = now
            .checked_add(LEASE_MS)
            .ok_or_else(|| Error::Invalid("invalid memory embedding lease deadline".into()))?;
        let (token, attempt) = tx.query_row(
            "INSERT INTO memory_embedding_jobs(profile,key,revision,generation,attempt,ready_ms,lease,lease_until)
             VALUES(?1,?2,?3,?4,1,?5,lower(hex(randomblob(16))),?6)
             ON CONFLICT(profile,key) DO UPDATE SET attempt=attempt+1,lease=excluded.lease,
                                                  lease_until=excluded.lease_until
             RETURNING lease,attempt",
            params![model.profile, key, revision, model.generation, now, deadline],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        tx.commit()?;
        Ok(Some(MemoryEmbeddingLease {
            model: model.clone(),
            key,
            revision,
            token,
            text,
            attempt,
        }))
    }

    pub fn publish_memory_embedding(
        &mut self,
        lease: &MemoryEmbeddingLease,
        values: &[f32],
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        let blob = normalized(values, lease.model.dimension)?
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        self.finish_memory_embedding(lease, Some(&blob), false, clock)
    }

    pub fn fail_memory_embedding(
        &mut self,
        lease: &MemoryEmbeddingLease,
        retryable: bool,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        self.finish_memory_embedding(lease, None, retryable, clock)
    }

    fn finish_memory_embedding(
        &mut self,
        lease: &MemoryEmbeddingLease,
        embedding: Option<&[u8]>,
        retryable: bool,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        let tx = self.write()?;
        let now = clock()?;
        let ready = if retryable {
            now.saturating_add(RETRY_DELAY_MS * (1 << (lease.attempt - 1)))
        } else {
            now
        };
        let changed = tx.execute(
            "UPDATE memory_embedding_jobs SET embedding=?1,terminal=?2,ready_ms=?3,lease=NULL,lease_until=NULL
             WHERE profile=?4 AND key=?5 AND revision=?6 AND generation=?7 AND lease=?8 AND lease_until>?9
               AND EXISTS (SELECT 1 FROM profile_memory n
                           JOIN memory_note_revisions r USING(profile,key)
                           JOIN memory_embedding_models m ON m.profile=n.profile
                           WHERE n.profile=?4 AND n.key=?5 AND r.revision=?6 AND m.generation=?7
                             AND (n.expires_ms IS NULL OR n.expires_ms>?9))",
            params![embedding, embedding.is_none() && !retryable, ready, lease.model.profile, lease.key,
                    lease.revision, lease.model.generation, lease.token, now],
        )?;
        if changed == 0 {
            return Err(Error::StaleLease);
        }
        tx.commit()?;
        Ok(())
    }

    /// Rank only current, unexpired notes in the captured profile. Results contain metadata only.
    pub fn rank_memory_embeddings(
        &self,
        model: &MemoryEmbeddingModel,
        values: &[f32],
        limit: usize,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<MemorySemanticPage> {
        if !(1..=MAX_RESULTS).contains(&limit) {
            return Err(Error::Invalid("invalid semantic search page size".into()));
        }
        let query = normalized(values, model.dimension)?;
        let snapshot = self.connection.unchecked_transaction()?;
        require_model(&snapshot, model)?;
        let now = clock()?;
        let mut statement = snapshot.prepare_cached(
            "SELECT n.key,n.updated_ms,n.expires_ms,j.embedding
             FROM profile_memory n JOIN memory_note_revisions r USING(profile,key)
             LEFT JOIN memory_embedding_jobs j ON j.profile=n.profile AND j.key=n.key
                  AND j.revision=r.revision AND j.generation=?2
             WHERE n.profile=?1 AND (n.expires_ms IS NULL OR n.expires_ms>?3)",
        )?;
        let mut rows = statement.query(params![model.profile, model.generation, now])?;
        let mut index_state = MemoryIndexState::Ready;
        let mut scored = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(blob) = row.get::<_, Option<Vec<u8>>>(3)? {
                scored.push((
                    similarity(&query, &blob)?,
                    RecalledMemory {
                        key: row.get(0)?,
                        updated_ms: row.get(1)?,
                        expires_ms: row.get(2)?,
                    },
                ));
            } else {
                index_state = MemoryIndexState::Indexing;
            }
        }
        scored
            .sort_by(|(left, a), (right, b)| right.total_cmp(left).then_with(|| a.key.cmp(&b.key)));
        Ok(MemorySemanticPage {
            index_state,
            items: scored
                .into_iter()
                .take(limit)
                .map(|(_, note)| note)
                .collect(),
        })
    }
}
