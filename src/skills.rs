//! Storage boundary for reviewed text skills and their per-profile grants.
use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_SKILL_PACKAGE_BYTES: usize = 128 * 1024;
const MAX_MARKDOWN_BYTES: usize = 16 * 1024;
const SKILL_REVISION_PAGE_SIZE: usize = 10;

pub(crate) const SCHEMA: &str = "
CREATE TABLE skill_revisions (
    skill_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    package_sha256 TEXT NOT NULL,
    title TEXT NOT NULL,
    markdown TEXT NOT NULL,
    submitted_by TEXT NOT NULL,
    submitted_ms INTEGER NOT NULL,
    PRIMARY KEY (skill_id, revision),
    UNIQUE (skill_id, revision, package_sha256)
);
CREATE TABLE skill_publications (
    skill_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    package_sha256 TEXT NOT NULL,
    published_by TEXT NOT NULL,
    published_ms INTEGER NOT NULL,
    PRIMARY KEY (skill_id, revision, package_sha256),
    FOREIGN KEY (skill_id, revision, package_sha256)
        REFERENCES skill_revisions(skill_id, revision, package_sha256)
);
CREATE TABLE skill_grants (
    profile TEXT NOT NULL,
    skill_id TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK(generation > 0),
    revision INTEGER,
    package_sha256 TEXT,
    PRIMARY KEY (profile, skill_id),
    CHECK ((revision IS NULL) = (package_sha256 IS NULL)),
    FOREIGN KEY (skill_id, revision, package_sha256)
        REFERENCES skill_publications(skill_id, revision, package_sha256)
);
CREATE TABLE skill_events (
    sequence INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    actor TEXT NOT NULL,
    skill_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    package_sha256 TEXT NOT NULL,
    profile TEXT,
    generation INTEGER,
    time_ms INTEGER NOT NULL,
    CHECK ((profile IS NULL) = (generation IS NULL)),
    FOREIGN KEY (skill_id, revision, package_sha256)
        REFERENCES skill_revisions(skill_id, revision, package_sha256)
);
PRAGMA user_version=8;
";

/// Scope supplied by the trusted caller from a live session and its configured role.
#[derive(Clone, Copy)]
pub enum SkillAccess<'a> {
    Operator(&'a str),
    Profile(&'a str),
    Legacy,
}

impl<'a> SkillAccess<'a> {
    pub(crate) fn operator(self) -> Result<&'a str> {
        match self {
            Self::Operator(actor) if valid_id(actor) => Ok(actor),
            _ => Err(Error::Forbidden),
        }
    }

    pub(crate) fn require_profile(self, profile: &str) -> Result<()> {
        match self {
            Self::Profile(scoped) if scoped == profile && valid_id(scoped) => Ok(()),
            _ => Err(Error::Forbidden),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    manifest: Manifest,
    markdown: String,
}

#[derive(Serialize)]
struct Binding<'a> {
    schema_version: u32,
    id: &'a str,
    title: &'a str,
    markdown_sha256: &'a str,
}

fn text_valid(text: &str, limit: usize, controls: &[u8]) -> bool {
    text.len() <= limit
        && !text.trim().is_empty()
        && text
            .bytes()
            .all(|byte| (byte >= 32 && byte != 127) || controls.contains(&byte))
}

impl Package {
    fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_SKILL_PACKAGE_BYTES {
            return Err(Error::Invalid("skill package exceeds 128 KiB".into()));
        }
        let package: Self = serde_json::from_slice(bytes)
            .map_err(|_| Error::Invalid("invalid skill package".into()))?;
        if package.manifest.schema_version != 1
            || !valid_id(&package.manifest.id)
            || !text_valid(&package.manifest.title, 120, &[])
            || !text_valid(&package.markdown, MAX_MARKDOWN_BYTES, b"\t\r\n")
        {
            return Err(Error::Invalid("invalid skill manifest or markdown".into()));
        }
        Ok(package)
    }

    fn digest(&self) -> Result<String> {
        let markdown_sha256 = format!("{:x}", Sha256::digest(self.markdown.as_bytes()));
        let canonical = serde_json::to_vec(&Binding {
            schema_version: self.manifest.schema_version,
            id: &self.manifest.id,
            title: &self.manifest.title,
            markdown_sha256: &markdown_sha256,
        })
        .map_err(|_| Error::Storage("cannot encode skill digest binding".into()))?;
        let mut digest = Sha256::new();
        digest.update(b"reddington:skill-package:v1\n");
        digest.update(canonical);
        Ok(format!("{:x}", digest.finalize()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillReference {
    pub skill_id: String,
    pub revision: i64,
    pub package_sha256: String,
}

impl SkillReference {
    pub fn validate(&self) -> Result<()> {
        let digest = &self.package_sha256;
        if !valid_id(&self.skill_id)
            || self.revision < 1
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Error::Invalid("invalid skill revision or digest".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillSelection {
    pub reference: SkillReference,
    pub generation: i64,
}

impl SkillSelection {
    pub fn validate(&self) -> Result<()> {
        self.reference.validate()?;
        if self.generation < 1 {
            return Err(Error::Invalid("generation must be positive".into()));
        }
        Ok(())
    }

    /// Resolve a selection against the snapshot used for the surrounding operation.
    pub(crate) fn admit(
        &self,
        db: &Connection,
        access: SkillAccess<'_>,
        profile: &str,
    ) -> Result<SkillAdmission> {
        let admission = resolve_skill_on(db, access, profile, &self.reference)?;
        if admission.generation != self.generation {
            return Err(Error::Forbidden);
        }
        Ok(admission)
    }
}

fn read_reference(row: &Row<'_>, start: usize) -> rusqlite::Result<SkillReference> {
    Ok(SkillReference {
        skill_id: row.get(start)?,
        revision: row.get(start + 1)?,
        package_sha256: row.get(start + 2)?,
    })
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillRevision {
    pub reference: SkillReference,
    pub title: String,
    pub markdown: String,
    pub source: &'static str,
    pub submitted_by: String,
    pub submitted_ms: i64,
    pub published_by: Option<String>,
    pub published_ms: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillRevisionSummary {
    pub reference: SkillReference,
    pub title: String,
    pub source: &'static str,
    pub submitted_by: String,
    pub submitted_ms: i64,
    pub published_by: Option<String>,
    pub published_ms: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillRevisionPage {
    pub entries: Vec<SkillRevisionSummary>,
    pub next_after: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillGrant {
    pub generation: i64,
    pub reference: Option<SkillReference>,
}

pub struct GrantChange<'a> {
    pub profile: &'a str,
    pub skill_id: &'a str,
    pub reference: Option<&'a SkillReference>,
    pub expected_generation: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillCatalogEntry {
    pub reference: SkillReference,
    pub title: String,
    pub generation: i64,
}

/// A resolution hint tied to the live profile of a future attachment request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillAdmission {
    profile: String,
    reference: SkillReference,
    generation: i64,
}

impl SkillAdmission {
    pub fn generation(&self) -> i64 {
        self.generation
    }

    pub(crate) fn attach(
        &self,
        db: &Connection,
        access: SkillAccess<'_>,
    ) -> Result<SkillAttachment> {
        access.require_profile(&self.profile)?;
        let r = &self.reference;
        let markdown = db.query_row(
            "SELECT revision.markdown FROM skill_grants AS grant JOIN skill_revisions AS revision
                  USING (skill_id,revision,package_sha256)
             WHERE grant.profile=?1 AND grant.skill_id=?2 AND grant.revision=?3
             AND grant.package_sha256=?4 AND grant.generation=?5",
            params![self.profile, r.skill_id, r.revision, r.package_sha256, self.generation],
            |row| row.get(0),
        ).optional()?.ok_or(Error::Forbidden)?;
        Ok(SkillAttachment {
            profile: self.profile.clone(),
            reference: r.clone(),
            markdown,
            trust: "untrusted_skill_text",
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillAttachment {
    pub profile: String,
    pub reference: SkillReference,
    pub markdown: String,
    pub trust: &'static str,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SkillEvent {
    pub sequence: i64,
    pub kind: String,
    pub actor: String,
    pub reference: SkillReference,
    pub profile: Option<String>,
    pub generation: Option<i64>,
    pub time_ms: i64,
}

fn record_event(
    db: &Connection,
    kind: &str,
    actor: &str,
    reference: &SkillReference,
    grant: Option<(&str, i64)>,
    now: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO skill_events(kind,actor,skill_id,revision,package_sha256,profile,generation,time_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            kind, actor, reference.skill_id, reference.revision, reference.package_sha256,
            grant.map(|(profile, _)| profile), grant.map(|(_, generation)| generation), now
        ],
    )?;
    Ok(())
}

fn head(db: &Connection, skill_id: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(revision),0) FROM skill_revisions WHERE skill_id=?1",
        [skill_id],
        |row| row.get(0),
    )?)
}

fn grant_row(db: &Connection, profile: &str, skill_id: &str) -> Result<SkillGrant> {
    let values = db
        .query_row(
            "SELECT generation,revision,package_sha256 FROM skill_grants WHERE profile=?1 AND skill_id=?2",
            params![profile, skill_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?, row.get::<_, Option<String>>(2)?)),
        )
        .optional()?;
    let Some((generation, revision, digest)) = values else {
        return Ok(SkillGrant {
            generation: 0,
            reference: None,
        });
    };
    let reference = match (revision, digest) {
        (None, None) => None,
        (Some(revision), Some(package_sha256)) => Some(SkillReference {
            skill_id: skill_id.into(),
            revision,
            package_sha256,
        }),
        _ => return Err(Error::Storage("invalid skill grant data".into())),
    };
    Ok(SkillGrant {
        generation,
        reference,
    })
}

fn resolve_skill_on(
    db: &Connection,
    access: SkillAccess<'_>,
    profile: &str,
    reference: &SkillReference,
) -> Result<SkillAdmission> {
    access.require_profile(profile)?;
    let grant = grant_row(db, profile, &reference.skill_id)?;
    if grant.reference.as_ref() != Some(reference) {
        return Err(Error::Forbidden);
    }
    Ok(SkillAdmission {
        profile: profile.into(),
        reference: reference.clone(),
        generation: grant.generation,
    })
}

impl SqliteStore {
    pub fn draft_skill(
        &mut self,
        access: SkillAccess<'_>,
        bytes: &[u8],
        expected_head: i64,
        now: i64,
    ) -> Result<SkillReference> {
        let actor = access.operator()?;
        let package = Package::parse(bytes)?;
        let package_sha256 = package.digest()?;
        let tx = self.write()?;
        let previous = head(&tx, &package.manifest.id)?;
        if previous != expected_head {
            return Err(Error::Conflict("skill head changed".into()));
        }
        let reference = SkillReference {
            skill_id: package.manifest.id,
            revision: previous.checked_add(1).ok_or(Error::Capacity)?,
            package_sha256,
        };
        tx.execute(
            "INSERT INTO skill_revisions(skill_id,revision,package_sha256,title,markdown,submitted_by,submitted_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                reference.skill_id, reference.revision, reference.package_sha256,
                package.manifest.title, package.markdown, actor, now
            ],
        )?;
        record_event(&tx, "skill.drafted", actor, &reference, None, now)?;
        tx.commit()?;
        Ok(reference)
    }

    pub fn inspect_skill(
        &self,
        access: SkillAccess<'_>,
        r: &SkillReference,
    ) -> Result<SkillRevision> {
        access.operator()?;
        self.connection.query_row(
            "SELECT revision.title,revision.markdown,revision.submitted_by,revision.submitted_ms,
                    publication.published_by,publication.published_ms
             FROM skill_revisions AS revision LEFT JOIN skill_publications AS publication
                  USING (skill_id,revision,package_sha256)
             WHERE revision.skill_id=?1 AND revision.revision=?2 AND revision.package_sha256=?3",
            params![r.skill_id, r.revision, r.package_sha256],
            |row| Ok(SkillRevision {
                reference: r.clone(), title: row.get(0)?, markdown: row.get(1)?,
                source: "operator_upload", submitted_by: row.get(2)?, submitted_ms: row.get(3)?,
                published_by: row.get(4)?, published_ms: row.get(5)?,
            }),
        ).optional()?.ok_or(Error::NotFound)
    }

    pub fn list_skill_revisions(
        &self,
        access: SkillAccess<'_>,
        after: Option<&str>,
    ) -> Result<SkillRevisionPage> {
        access.operator()?;
        let (skill_id, revision) = match after {
            None => ("", 0),
            Some(cursor) => cursor
                .split_once('.')
                .and_then(|(id, revision)| Some((id, revision.parse::<i64>().ok()?)))
                .filter(|(id, revision)| valid_id(id) && *revision > 0)
                .ok_or_else(|| Error::Invalid("invalid skill revision cursor".into()))?,
        };
        let mut query = self.connection.prepare(
            "SELECT r.skill_id,r.revision,r.package_sha256,r.title,r.submitted_by,r.submitted_ms,
                    p.published_by,p.published_ms
             FROM skill_revisions AS r LEFT JOIN skill_publications AS p
                  USING (skill_id,revision,package_sha256)
             WHERE (r.skill_id,r.revision) > (?1,?2)
             ORDER BY r.skill_id,r.revision LIMIT ?3",
        )?;
        let mut entries = query
            .query_map(
                params![skill_id, revision, SKILL_REVISION_PAGE_SIZE + 1],
                |row| {
                    Ok(SkillRevisionSummary {
                        reference: read_reference(row, 0)?,
                        title: row.get(3)?,
                        source: "operator_upload",
                        submitted_by: row.get(4)?,
                        submitted_ms: row.get(5)?,
                        published_by: row.get(6)?,
                        published_ms: row.get(7)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let has_more = entries.len() > SKILL_REVISION_PAGE_SIZE;
        entries.truncate(SKILL_REVISION_PAGE_SIZE);
        let next_after = entries
            .last()
            .filter(|_| has_more)
            .map(|entry| format!("{}.{}", entry.reference.skill_id, entry.reference.revision));
        Ok(SkillRevisionPage {
            entries,
            next_after,
        })
    }

    pub fn publish_skill(
        &mut self,
        access: SkillAccess<'_>,
        r: &SkillReference,
        now: i64,
    ) -> Result<()> {
        let actor = access.operator()?;
        let tx = self.write()?;
        if head(&tx, &r.skill_id)? != r.revision {
            return Err(Error::Conflict("skill review is stale".into()));
        }
        let inserted = tx.execute(
            "INSERT INTO skill_publications(skill_id,revision,package_sha256,published_by,published_ms)
             SELECT skill_id,revision,package_sha256,?4,?5 FROM skill_revisions
             WHERE skill_id=?1 AND revision=?2 AND package_sha256=?3
             ON CONFLICT(skill_id,revision,package_sha256) DO NOTHING",
            params![r.skill_id, r.revision, r.package_sha256, actor, now],
        )?;
        if inserted != 1 {
            return Err(Error::Conflict("skill review is stale".into()));
        }
        record_event(&tx, "skill.published", actor, r, None, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn profile_skill_grant(
        &self,
        access: SkillAccess<'_>,
        profile: &str,
        skill_id: &str,
    ) -> Result<SkillGrant> {
        access.operator()?;
        grant_row(&self.connection, profile, skill_id)
    }

    pub fn change_skill_grant(
        &mut self,
        access: SkillAccess<'_>,
        configured_profiles: &[&str],
        change: GrantChange<'_>,
        now: i64,
    ) -> Result<SkillGrant> {
        let actor = access.operator()?;
        if !valid_id(change.profile) || !configured_profiles.contains(&change.profile) {
            return Err(Error::Forbidden);
        }
        if !valid_id(change.skill_id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        let tx = self.write()?;
        let current = grant_row(&tx, change.profile, change.skill_id)?;
        if current.generation != change.expected_generation {
            return Err(Error::Conflict("profile skill grant changed".into()));
        }
        if let Some(reference) = change.reference {
            let published: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM skill_publications
                 WHERE skill_id=?1 AND revision=?2 AND package_sha256=?3)",
                params![
                    change.skill_id,
                    reference.revision,
                    reference.package_sha256
                ],
                |row| row.get(0),
            )?;
            if !published || reference.skill_id != change.skill_id {
                return Err(Error::Conflict(
                    "a published skill revision is required".into(),
                ));
            }
        }
        if current.reference.as_ref() == change.reference {
            return Ok(current);
        }
        let generation = current.generation.checked_add(1).ok_or(Error::Capacity)?;
        tx.execute(
            "INSERT INTO skill_grants(profile,skill_id,generation,revision,package_sha256)
             VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(profile,skill_id) DO UPDATE SET generation=excluded.generation,
                 revision=excluded.revision,package_sha256=excluded.package_sha256",
            params![
                change.profile,
                change.skill_id,
                generation,
                change.reference.map(|r| r.revision),
                change.reference.map(|r| r.package_sha256.as_str())
            ],
        )?;
        let (kind, evidence) = match change.reference {
            Some(reference) => ("skill.granted", reference),
            None => (
                "skill.revoked",
                current
                    .reference
                    .as_ref()
                    .ok_or_else(|| Error::Storage("missing skill grant".into()))?,
            ),
        };
        record_event(
            &tx,
            kind,
            actor,
            evidence,
            Some((change.profile, generation)),
            now,
        )?;
        tx.commit()?;
        Ok(SkillGrant {
            generation,
            reference: change.reference.cloned(),
        })
    }

    pub fn list_profile_skills(
        &self,
        access: SkillAccess<'_>,
        profile: &str,
    ) -> Result<Vec<SkillCatalogEntry>> {
        access.require_profile(profile)?;
        let mut query = self.connection.prepare(
            "SELECT grant.skill_id,grant.revision,grant.package_sha256,revision.title,grant.generation
             FROM skill_grants AS grant JOIN skill_revisions AS revision
                  USING (skill_id,revision,package_sha256)
             WHERE grant.profile=?1 ORDER BY grant.skill_id",
        )?;
        let rows = query.query_map([profile], |row| {
            Ok(SkillCatalogEntry {
                reference: read_reference(row, 0)?,
                title: row.get(3)?,
                generation: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn resolve_skill(
        &self,
        access: SkillAccess<'_>,
        profile: &str,
        reference: &SkillReference,
    ) -> Result<SkillAdmission> {
        resolve_skill_on(&self.connection, access, profile, reference)
    }

    pub fn attach_skill(
        &self,
        access: SkillAccess<'_>,
        admission: &SkillAdmission,
    ) -> Result<SkillAttachment> {
        admission.attach(&self.connection, access)
    }

    pub fn read_skill_selection(
        &self,
        access: SkillAccess<'_>,
        profile: &str,
        selection: &SkillSelection,
    ) -> Result<SkillAttachment> {
        selection
            .admit(&self.connection, access, profile)?
            .attach(&self.connection, access)
    }

    pub fn skill_events(
        &self,
        access: SkillAccess<'_>,
        after: i64,
        limit: u32,
    ) -> Result<Vec<SkillEvent>> {
        access.operator()?;
        let mut query = self.connection.prepare(
            "SELECT sequence,kind,actor,skill_id,revision,package_sha256,profile,generation,time_ms
             FROM skill_events WHERE sequence>?1 ORDER BY sequence LIMIT ?2",
        )?;
        let rows = query.query_map(params![after, limit.clamp(1, 200)], |row| {
            Ok(SkillEvent {
                sequence: row.get(0)?,
                kind: row.get(1)?,
                actor: row.get(2)?,
                reference: read_reference(row, 3)?,
                profile: row.get(6)?,
                generation: row.get(7)?,
                time_ms: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
