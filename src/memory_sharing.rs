//! Persistence for grants over current note revisions. Callers supply live identity scopes.
use crate::agent::RecalledMemory;
use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub(crate) const SHARE_SCHEMA_VERSION: i64 = 11;
pub(crate) const SCHEMA_VERSION: i64 = 12;
pub(crate) const SCHEMA: &str = "
CREATE TABLE memory_note_revisions (
    profile TEXT NOT NULL,
    key TEXT NOT NULL,
    revision TEXT NOT NULL UNIQUE,
    PRIMARY KEY (profile,key),
    FOREIGN KEY (profile,key) REFERENCES profile_memory(profile,key) ON DELETE CASCADE
);
INSERT INTO memory_note_revisions(profile,key,revision)
    SELECT profile,key,lower(hex(randomblob(16))) FROM profile_memory;
CREATE TRIGGER memory_note_revision_insert AFTER INSERT ON profile_memory BEGIN
    INSERT INTO memory_note_revisions(profile,key,revision)
        VALUES(NEW.profile,NEW.key,lower(hex(randomblob(16))));
END;
CREATE TRIGGER memory_note_revision_update AFTER UPDATE ON profile_memory BEGIN
    UPDATE memory_note_revisions SET revision=lower(hex(randomblob(16)))
        WHERE profile=OLD.profile AND key=OLD.key;
END;
CREATE TABLE memory_shares (
    id TEXT PRIMARY KEY NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    issuer TEXT NOT NULL,
    owner TEXT NOT NULL,
    issuer_affiliation TEXT NOT NULL,
    request_key TEXT NOT NULL,
    note_key TEXT NOT NULL,
    note_revision TEXT NOT NULL,
    recipient TEXT NOT NULL,
    recipient_profile TEXT NOT NULL,
    recipient_affiliation TEXT NOT NULL,
    use TEXT NOT NULL CHECK(use IN ('read','read_and_local_turn')),
    created_ms INTEGER NOT NULL,
    expires_ms INTEGER NOT NULL CHECK(expires_ms>created_ms),
    revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0,1)),
    UNIQUE (issuer,owner,issuer_affiliation,request_key),
    CHECK (owner <> recipient_profile)
);
CREATE INDEX memory_shares_owner ON memory_shares(owner,expires_ms,id);
CREATE INDEX memory_shares_recipient ON memory_shares(recipient_profile,recipient,recipient_affiliation,id);
CREATE INDEX memory_shares_expiry ON memory_shares(expires_ms,id);
PRAGMA user_version=11;
";
pub(crate) const AUDIT_SCHEMA: &str = "
CREATE TABLE memory_share_audit (
    id INTEGER PRIMARY KEY,
    share_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    owner TEXT NOT NULL,
    operation TEXT NOT NULL CHECK(operation IN ('issued','revoked')),
    timestamp_ms INTEGER NOT NULL
);
PRAGMA user_version=12;
";

const MAX_GRANT_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
const MAX_ACTIVE: usize = 32;
const MAX_RETAINED: usize = 128;
const MAX_PAGE: usize = 16;

const ACTIVE_SHARES: &str = "
WITH members AS (
    SELECT value->>'principal' AS principal, value->>'profile' AS profile,
           value->>'affiliation' AS affiliation FROM json_each(?1)
), active AS (
    SELECT g.*, n.updated_ms, n.value
    FROM memory_shares g
    JOIN memory_note_revisions v ON v.profile=g.owner AND v.key=g.note_key AND v.revision=g.note_revision
    JOIN profile_memory n ON n.profile=v.profile AND n.key=v.key
    WHERE g.revoked=0 AND g.expires_ms>?2 AND (n.expires_ms IS NULL OR n.expires_ms>?2)
        AND EXISTS(SELECT 1 FROM members m WHERE m.principal=g.issuer AND m.profile=g.owner
                                              AND m.affiliation=g.issuer_affiliation)
        AND EXISTS(SELECT 1 FROM members m WHERE m.principal=g.recipient AND m.profile=g.recipient_profile
                                              AND m.affiliation=g.recipient_affiliation)
)
";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryMember {
    pub principal: String,
    pub profile: String,
    pub affiliation: String,
}

impl MemoryMember {
    pub(crate) fn require_current(&self, configured: &[Self]) -> Result<()> {
        if !valid_id(&self.principal)
            || !valid_id(&self.profile)
            || !valid_id(&self.affiliation)
            || !configured.contains(self)
        {
            return Err(Error::Forbidden);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareUse {
    Read,
    ReadAndLocalTurn,
}

impl ShareUse {
    fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ReadAndLocalTurn => "read_and_local_turn",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryShareRequest {
    pub key: String,
    pub revision: String,
    pub recipient: MemoryMember,
    pub usage: ShareUse,
    pub expires_ms: i64,
    pub request_key: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ShareableMemory {
    pub revision: String,
    pub note: RecalledMemory,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct MemoryShare {
    pub id: String,
    pub owner: String,
    pub key: String,
    pub revision: String,
    pub updated_ms: i64,
    pub expires_ms: i64,
    pub usage: ShareUse,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SharedMemory {
    pub share: MemoryShare,
    pub value: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SharedMemoryPage {
    pub items: Vec<MemoryShare>,
    pub next_after: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct OutgoingMemoryShare {
    pub share: MemoryShare,
    pub recipient: String,
    pub recipient_profile: String,
}

#[derive(Debug, Serialize)]
pub struct OutgoingMemoryPage {
    pub items: Vec<OutgoingMemoryShare>,
    pub next_after: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MemoryShareAudit {
    pub id: i64,
    pub share_id: String,
    pub actor: String,
    pub owner: String,
    pub operation: String,
    pub timestamp_ms: i64,
}

fn audit(
    db: &Connection,
    owner: &MemoryMember,
    share_id: &str,
    operation: &str,
    now: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO memory_share_audit(share_id,actor,owner,operation,timestamp_ms) VALUES(?1,?2,?3,?4,?5)",
        params![share_id, owner.principal, owner.profile, operation, now],
    )?;
    Ok(())
}

pub(crate) fn share_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn share_row(row: &Row<'_>) -> rusqlite::Result<MemoryShare> {
    let usage = match row.get_ref(6)?.as_str()? {
        "read" => ShareUse::Read,
        "read_and_local_turn" => ShareUse::ReadAndLocalTurn,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(MemoryShare {
        id: row.get(0)?,
        owner: row.get(1)?,
        key: row.get(2)?,
        revision: row.get(3)?,
        updated_ms: row.get(4)?,
        expires_ms: row.get(5)?,
        usage,
    })
}

pub(crate) fn shared_memory_for_turn(
    connection: &Connection,
    recipient: &MemoryMember,
    configured: &[MemoryMember],
    id: &str,
    now: i64,
) -> Result<SharedMemory> {
    let members = crate::sqlite::encode(&configured)?;
    connection
        .query_row(
            &format!(
                "{ACTIVE_SHARES}
        SELECT id,owner,note_key,note_revision,updated_ms,expires_ms,use,value FROM active
        WHERE recipient=?3 AND recipient_profile=?4 AND recipient_affiliation=?5 AND id=?6
            AND use='read_and_local_turn'"
            ),
            params![
                members,
                now,
                recipient.principal,
                recipient.profile,
                recipient.affiliation,
                id
            ],
            |row| {
                Ok(SharedMemory {
                    share: share_row(row)?,
                    value: row.get(7)?,
                })
            },
        )
        .optional()?
        .ok_or(Error::NotFound)
}

impl SqliteStore {
    pub fn shareable_memory(
        &self,
        owner: &MemoryMember,
        configured: &[MemoryMember],
        key: &str,
        now: i64,
    ) -> Result<ShareableMemory> {
        owner.require_current(configured)?;
        if !valid_id(key) {
            return Err(Error::Invalid("invalid memory key".into()));
        }
        self.connection
            .query_row(
                "SELECT v.revision,n.updated_ms,n.expires_ms FROM profile_memory n
                 JOIN memory_note_revisions v ON v.profile=n.profile AND v.key=n.key
                 WHERE n.profile=?1 AND n.key=?2 AND (n.expires_ms IS NULL OR n.expires_ms>?3)",
                params![owner.profile, key, now],
                |row| {
                    Ok(ShareableMemory {
                        revision: row.get(0)?,
                        note: RecalledMemory {
                            key: key.into(),
                            updated_ms: row.get(1)?,
                            expires_ms: row.get(2)?,
                        },
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn issue_memory_share(
        &mut self,
        owner: &MemoryMember,
        configured: &[MemoryMember],
        request: MemoryShareRequest,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<MemoryShare> {
        owner.require_current(configured)?;
        request.recipient.require_current(configured)?;
        if owner.profile == request.recipient.profile {
            return Err(Error::Forbidden);
        }
        if !valid_id(&request.key)
            || !valid_id(&request.request_key)
            || !share_id(&request.revision)
        {
            return Err(Error::Invalid("invalid memory share reference".into()));
        }
        let members = crate::sqlite::encode(&configured)?;
        let tx = self.write()?;
        let now = clock()?;
        if !request
            .expires_ms
            .checked_sub(now)
            .is_some_and(|span| (1..=MAX_GRANT_MS).contains(&span))
        {
            return Err(Error::Invalid(
                "memory share expiry must be in the next 30 days".into(),
            ));
        }
        let note = tx
            .query_row(
                "SELECT n.updated_ms,n.expires_ms FROM profile_memory n
             JOIN memory_note_revisions v ON v.profile=n.profile AND v.key=n.key
             WHERE n.profile=?1 AND n.key=?2 AND v.revision=?3",
                params![owner.profile, request.key, request.revision],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
            )
            .optional()?
            .ok_or_else(|| Error::Conflict("memory share source revision changed".into()))?;
        if note.1.is_some_and(|expiry| request.expires_ms > expiry) {
            return Err(Error::Invalid(
                "memory share expiry exceeds the note deadline".into(),
            ));
        }
        let recipient = &request.recipient;
        let existing = tx.query_row(
            "SELECT id, revoked=0 AND note_key=?5 AND note_revision=?6 AND recipient=?7
                      AND recipient_profile=?8 AND recipient_affiliation=?9 AND use=?10 AND expires_ms=?11
             FROM memory_shares WHERE issuer=?1 AND owner=?2 AND issuer_affiliation=?3 AND request_key=?4",
            params![owner.principal, owner.profile, owner.affiliation, request.request_key, request.key,
                request.revision, recipient.principal, recipient.profile, recipient.affiliation,
                request.usage.as_str(), request.expires_ms],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        ).optional()?;
        let id = match existing {
            Some((id, true)) => id,
            Some((_, false)) => {
                return Err(Error::Conflict("memory share request already used".into()));
            }
            None => {
                tx.execute(
                    "DELETE FROM memory_shares WHERE owner=?1 AND expires_ms<=?2",
                    params![owner.profile, now],
                )?;
                let counts = tx.query_row(
                    &format!(
                        "{ACTIVE_SHARES} SELECT
                       (SELECT count(*) FROM active WHERE owner=?3),
                       (SELECT count(*) FROM active WHERE recipient_profile=?4),
                       (SELECT count(*) FROM memory_shares WHERE owner=?3)"
                    ),
                    params![members, now, owner.profile, recipient.profile],
                    |row| {
                        Ok((
                            row.get::<_, usize>(0)?,
                            row.get::<_, usize>(1)?,
                            row.get::<_, usize>(2)?,
                        ))
                    },
                )?;
                if counts.0 >= MAX_ACTIVE || counts.1 >= MAX_ACTIVE || counts.2 >= MAX_RETAINED {
                    return Err(Error::Conflict("memory share capacity reached".into()));
                }
                let id: String = tx.query_row(
                    "INSERT INTO memory_shares(issuer,owner,issuer_affiliation,request_key,note_key,
                         note_revision,recipient,recipient_profile,recipient_affiliation,use,created_ms,expires_ms)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) RETURNING id",
                    params![owner.principal, owner.profile, owner.affiliation, request.request_key, request.key,
                        request.revision, recipient.principal, recipient.profile, recipient.affiliation,
                        request.usage.as_str(), now, request.expires_ms],
                    |row| row.get(0),
                )?;
                audit(&tx, owner, &id, "issued", now)?;
                id
            }
        };
        tx.commit()?;
        Ok(MemoryShare {
            id,
            owner: owner.profile.clone(),
            key: request.key,
            revision: request.revision,
            updated_ms: note.0,
            expires_ms: request.expires_ms,
            usage: request.usage,
        })
    }

    pub fn revoke_memory_share(
        &mut self,
        owner: &MemoryMember,
        configured: &[MemoryMember],
        id: &str,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        owner.require_current(configured)?;
        if !share_id(id) {
            return Err(Error::NotFound);
        }
        let tx = self.write()?;
        let now = clock()?;
        let matched = tx.execute(
            "UPDATE memory_shares SET revoked=1 WHERE id=?1 AND owner=?2 AND revoked=0",
            params![id, owner.profile],
        )?;
        if matched > 0 {
            audit(&tx, owner, id, "revoked", now)?;
        } else if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_shares WHERE id=?1 AND owner=?2)",
            params![id, owner.profile],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn read_shared_memory(
        &self,
        recipient: &MemoryMember,
        configured: &[MemoryMember],
        id: &str,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<SharedMemory> {
        recipient.require_current(configured)?;
        if !share_id(id) {
            return Err(Error::NotFound);
        }
        let members = crate::sqlite::encode(&configured)?;
        let mut stmt = self.connection.prepare_cached(&format!(
            "{ACTIVE_SHARES}
            SELECT id,owner,note_key,note_revision,updated_ms,expires_ms,use,value FROM active
            WHERE recipient=?3 AND recipient_profile=?4 AND recipient_affiliation=?5 AND id=?6"
        ))?;
        stmt.query_row(
            params![
                members,
                clock()?,
                recipient.principal,
                recipient.profile,
                recipient.affiliation,
                id
            ],
            |row| {
                Ok(SharedMemory {
                    share: share_row(row)?,
                    value: row.get(7)?,
                })
            },
        )
        .optional()?
        .ok_or(Error::NotFound)
    }

    pub fn list_shared_memory(
        &self,
        recipient: &MemoryMember,
        configured: &[MemoryMember],
        limit: usize,
        after: Option<&str>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<SharedMemoryPage> {
        recipient.require_current(configured)?;
        if !(1..=MAX_PAGE).contains(&limit) || after.is_some_and(|id| !share_id(id)) {
            return Err(Error::Invalid("invalid shared memory page".into()));
        }
        let members = crate::sqlite::encode(&configured)?;
        let mut stmt = self.connection.prepare_cached(&format!(
            "{ACTIVE_SHARES}
            SELECT id,owner,note_key,note_revision,updated_ms,expires_ms,use FROM active
            WHERE recipient=?3 AND recipient_profile=?4 AND recipient_affiliation=?5 AND id>?6
            ORDER BY id LIMIT ?7"
        ))?;
        let mut items = stmt
            .query_map(
                params![
                    members,
                    clock()?,
                    recipient.principal,
                    recipient.profile,
                    recipient.affiliation,
                    after.unwrap_or(""),
                    limit + 1
                ],
                share_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next_after = if items.len() > limit {
            items.truncate(limit);
            items.last().map(|item| item.id.clone())
        } else {
            None
        };
        Ok(SharedMemoryPage { items, next_after })
    }

    pub fn prune_expired_memory_shares(
        &mut self,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<usize> {
        let tx = self.write()?;
        let count = tx.execute(
            "DELETE FROM memory_shares WHERE id IN (SELECT id FROM memory_shares WHERE expires_ms<=?1
               ORDER BY expires_ms,id LIMIT ?2)", params![clock()?, MAX_RETAINED],
        )?;
        tx.commit()?;
        Ok(count)
    }

    pub fn list_outgoing_memory_shares(
        &self,
        owner: &MemoryMember,
        configured: &[MemoryMember],
        limit: usize,
        after: Option<&str>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<OutgoingMemoryPage> {
        owner.require_current(configured)?;
        if !(1..=MAX_PAGE).contains(&limit) || after.is_some_and(|id| !share_id(id)) {
            return Err(Error::Invalid("invalid shared memory page".into()));
        }
        let members = crate::sqlite::encode(&configured)?;
        let mut stmt = self.connection.prepare_cached(&format!("{ACTIVE_SHARES}
            SELECT id,owner,note_key,note_revision,updated_ms,expires_ms,use,recipient,recipient_profile
            FROM active WHERE owner=?3 AND id>?4 ORDER BY id LIMIT ?5"))?;
        let mut items = stmt
            .query_map(
                params![
                    members,
                    clock()?,
                    owner.profile,
                    after.unwrap_or(""),
                    limit + 1
                ],
                |row| {
                    Ok(OutgoingMemoryShare {
                        share: share_row(row)?,
                        recipient: row.get(7)?,
                        recipient_profile: row.get(8)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next_after = if items.len() > limit {
            items.truncate(limit);
            items.last().map(|item| item.share.id.clone())
        } else {
            None
        };
        Ok(OutgoingMemoryPage { items, next_after })
    }

    pub fn memory_share_audit(&self, after: i64) -> Result<Vec<MemoryShareAudit>> {
        let mut stmt = self.connection.prepare_cached(
            "SELECT id,share_id,actor,owner,operation,timestamp_ms FROM memory_share_audit
             WHERE id>?1 ORDER BY id LIMIT 100",
        )?;
        let events = stmt.query_map([after], |row| {
            Ok(MemoryShareAudit {
                id: row.get(0)?,
                share_id: row.get(1)?,
                actor: row.get(2)?,
                owner: row.get(3)?,
                operation: row.get(4)?,
                timestamp_ms: row.get(5)?,
            })
        })?;
        Ok(events.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
