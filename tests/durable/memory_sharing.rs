use super::{Database, remove_memory_sharing_schema};
use reddington::agent::MemoryRetention;
use reddington::memory_sharing::{MemoryMember, MemoryShareRequest, ShareUse};
use reddington::model::Error;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use std::sync::Barrier;

fn member(principal: &str, profile: &str, affiliation: &str) -> MemoryMember {
    MemoryMember {
        principal: principal.into(),
        profile: profile.into(),
        affiliation: affiliation.into(),
    }
}

fn members() -> [MemoryMember; 3] {
    [
        member("author", "alpha", "owner-v1"),
        member("recipient", "beta", "beta-v1"),
        member("peer", "beta", "peer-v1"),
    ]
}

fn draft(store: &SqliteStore, members: &[MemoryMember], request_key: &str) -> MemoryShareRequest {
    MemoryShareRequest {
        key: "note".into(),
        revision: store
            .shareable_memory(&members[0], members, "note", 15)
            .unwrap()
            .revision,
        recipient: members[1].clone(),
        usage: ShareUse::Read,
        expires_ms: 100,
        request_key: request_key.into(),
    }
}

#[test]
fn v10_notes_gain_opaque_revisions_without_changing_private_reads() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    let members = members();
    store
        .remember_with_retention(
            "alpha",
            "note",
            "timed original".into(),
            Some(MemoryRetention::Until { expires_ms: 120 }),
            || Ok(10),
        )
        .unwrap();
    let original = serde_json::to_value(store.recall_at("alpha", "note", 11).unwrap()).unwrap();
    drop(store);
    let v10 = Connection::open(&file).unwrap();
    remove_memory_sharing_schema(&v10);
    v10.execute_batch("PRAGMA user_version=10").unwrap();
    drop(v10);
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        10
    );
    let mut upgraded = path.open();
    assert_eq!(
        serde_json::to_value(upgraded.recall_at("alpha", "note", 11).unwrap()).unwrap(),
        original
    );
    let request = draft(&upgraded, &members, "initial");
    let share = upgraded
        .issue_memory_share(&members[0], &members, request.clone(), || Ok(15))
        .unwrap();
    upgraded
        .remember("alpha", "note", "timed original".into(), 10)
        .unwrap();
    assert_eq!(
        serde_json::to_value(upgraded.recall_at("alpha", "note", 11).unwrap()).unwrap(),
        original
    );
    let replaced = draft(&upgraded, &members, "next");
    assert_ne!(replaced.revision, request.revision);
    assert_eq!(
        upgraded.read_shared_memory(&members[1], &members, &share.id, || Ok(15)),
        Err(Error::NotFound)
    );
    upgraded
        .forget_with_clock("alpha", "note", || Ok(15))
        .unwrap();
    upgraded
        .remember("alpha", "note", "recreated".into(), 10)
        .unwrap();
    assert_ne!(
        draft(&upgraded, &members, "again").revision,
        replaced.revision
    );
    assert!(matches!(
        upgraded.issue_memory_share(&members[0], &members, request, || Ok(16)),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn shares_follow_both_current_affiliations_expiry_and_catalog_scope() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    let [owner, recipient, peer] = &members;
    store
        .remember("alpha", "note", "private payload".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "give");
    let first = store
        .issue_memory_share(owner, &members, request.clone(), || Ok(15))
        .unwrap();
    assert_eq!(
        store
            .issue_memory_share(owner, &members, request, || Ok(16))
            .unwrap(),
        first
    );
    store
        .issue_memory_share(owner, &members, draft(&store, &members, "other"), || Ok(16))
        .unwrap();
    let page = store
        .list_shared_memory(recipient, &members, 1, None, || Ok(20))
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(
        !serde_json::to_string(&page)
            .unwrap()
            .contains("private payload")
    );
    let next = store
        .list_shared_memory(recipient, &members, 1, page.next_after.as_deref(), || {
            Ok(20)
        })
        .unwrap();
    assert_eq!(next.items.len(), 1);
    assert_ne!(page.items[0].id, next.items[0].id);
    assert!(next.next_after.is_none());
    assert_eq!(
        store
            .read_shared_memory(recipient, &members, &first.id, || Ok(99))
            .unwrap()
            .value,
        "private payload"
    );
    assert_eq!(
        store.read_shared_memory(recipient, &members, &first.id, || Ok(100)),
        Err(Error::NotFound)
    );
    assert_eq!(
        store.read_shared_memory(peer, &members, &first.id, || Ok(20)),
        Err(Error::NotFound)
    );
    assert!(
        store
            .list_shared_memory(peer, &members, 16, None, || Ok(20))
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        store.revoke_memory_share(peer, &members, &first.id, || Ok(21)),
        Err(Error::NotFound)
    );
    let reassigned = [
        owner.clone(),
        member("recipient", "beta", "beta-v2"),
        peer.clone(),
    ];
    assert_eq!(
        store.read_shared_memory(&reassigned[1], &reassigned, &first.id, || Ok(20)),
        Err(Error::NotFound)
    );
    assert_eq!(
        store.read_shared_memory(recipient, &members[1..], &first.id, || Ok(20)),
        Err(Error::NotFound)
    );
    assert_eq!(store.prune_expired_memory_shares(|| Ok(100)).unwrap(), 2);
}

#[test]
fn concurrent_retries_deduplicate_and_revocation_orders_subsequent_reads() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "private".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "same");
    let barrier = Barrier::new(2);
    let issue = || {
        let mut connection = path.open();
        barrier.wait();
        connection
            .issue_memory_share(&members[0], &members, request.clone(), || Ok(20))
            .unwrap()
    };
    let first = std::thread::scope(|tasks| {
        let peer = tasks.spawn(issue);
        let first = issue();
        assert_eq!(first, peer.join().unwrap());
        first
    });
    let another = path.open();
    assert_eq!(
        another
            .read_shared_memory(&members[1], &members, &first.id, || Ok(20))
            .unwrap()
            .value,
        "private"
    );
    store
        .revoke_memory_share(&members[0], &members, &first.id, || Ok(21))
        .unwrap();
    assert_eq!(
        another.read_shared_memory(&members[1], &members, &first.id, || Ok(21)),
        Err(Error::NotFound)
    );
    assert!(matches!(
        store.issue_memory_share(&members[0], &members, request, || Ok(21)),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn other_connection_never_observes_a_later_body_through_an_old_grant() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "private".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "give");
    let grant = store
        .issue_memory_share(&members[0], &members, request, || Ok(15))
        .unwrap();
    let mut other = Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let write = other
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    write
        .execute(
            "UPDATE profile_memory SET value='updated' WHERE profile='alpha' AND key='note'",
            [],
        )
        .unwrap();
    assert_eq!(
        store
            .read_shared_memory(&members[1], &members, &grant.id, || Ok(20))
            .unwrap()
            .value,
        "private"
    );
    write.commit().unwrap();
    assert_eq!(
        store.read_shared_memory(&members[1], &members, &grant.id, || Ok(21)),
        Err(Error::NotFound)
    );
    assert_eq!(
        store.recall_at("alpha", "note", 21).unwrap().value,
        "updated"
    );
}

#[test]
fn capacity_applies_to_both_profiles_and_tombstone_reclamation_is_bounded() {
    let path = Database::new();
    let mut store = path.open();
    let mut members = members().to_vec();
    members.push(member("second-author", "gamma", "gamma-v1"));
    members.push(member("extra-recipient", "delta", "delta-v1"));
    store
        .remember("alpha", "note", "source".into(), 10)
        .unwrap();
    store
        .remember("gamma", "note", "source".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "base");
    let mut id = String::new();
    for index in 0..32 {
        id = store
            .issue_memory_share(
                &members[0],
                &members,
                MemoryShareRequest {
                    request_key: format!("grant-{index}"),
                    ..request.clone()
                },
                || Ok(15),
            )
            .unwrap()
            .id;
    }
    let other_recipient = MemoryShareRequest {
        recipient: members[4].clone(),
        ..request.clone()
    };
    assert!(matches!(
        store.issue_memory_share(&members[0], &members, other_recipient, || Ok(15)),
        Err(Error::Conflict(_))
    ));
    let gamma_note = store
        .shareable_memory(&members[3], &members, "note", 15)
        .unwrap();
    let other_owner = MemoryShareRequest {
        revision: gamma_note.revision,
        ..request.clone()
    };
    assert!(matches!(
        store.issue_memory_share(&members[3], &members, other_owner, || Ok(15)),
        Err(Error::Conflict(_))
    ));
    store
        .revoke_memory_share(&members[0], &members, &id, || Ok(21))
        .unwrap();
    for index in 32..128 {
        let added = store
            .issue_memory_share(
                &members[0],
                &members,
                MemoryShareRequest {
                    request_key: format!("grant-{index}"),
                    ..request.clone()
                },
                || Ok(15),
            )
            .unwrap();
        store
            .revoke_memory_share(&members[0], &members, &added.id, || Ok(21))
            .unwrap();
    }
    assert!(matches!(
        store.issue_memory_share(&members[0], &members, request.clone(), || Ok(15)),
        Err(Error::Conflict(_))
    ));
    assert_eq!(store.prune_expired_memory_shares(|| Ok(100)).unwrap(), 128);
    assert!(
        store
            .issue_memory_share(
                &members[0],
                &members,
                MemoryShareRequest {
                    expires_ms: 200,
                    ..request
                },
                || Ok(100)
            )
            .is_ok()
    );
}

#[test]
fn recovery_snapshot_revokes_grants_and_preserves_tombstones_and_notes() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "still private".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "original");
    let shared = store
        .issue_memory_share(&members[0], &members, request.clone(), || Ok(15))
        .unwrap();
    let backup = path.0.join("restored.sqlite");
    assert_eq!(
        reddington::backup::create(&path.0.join("ledger.sqlite"), &backup)
            .unwrap()
            .schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    let mut restored = SqliteStore::open(backup).unwrap();
    assert_eq!(
        restored.recall_at("alpha", "note", 20).unwrap().value,
        "still private"
    );
    assert_eq!(
        restored.read_shared_memory(&members[1], &members, &shared.id, || Ok(20)),
        Err(Error::NotFound)
    );
    assert!(matches!(
        restored.issue_memory_share(&members[0], &members, request, || Ok(20)),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        store
            .read_shared_memory(&members[1], &members, &shared.id, || Ok(20))
            .unwrap()
            .value,
        "still private"
    );
}

#[test]
fn audit_failures_roll_back_grant_changes_and_retries_do_not_duplicate_events() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "audited body".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "audit");
    let config = Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let reject_audit = "CREATE TRIGGER reject_audit BEFORE INSERT ON memory_share_audit
                        BEGIN SELECT RAISE(ABORT,'audit fixture'); END;";
    config.execute_batch(reject_audit).unwrap();
    assert!(matches!(
        store.issue_memory_share(&members[0], &members, request.clone(), || Ok(15)),
        Err(Error::Storage(_))
    ));
    assert!(
        store
            .list_shared_memory(&members[1], &members, 10, None, || Ok(15))
            .unwrap()
            .items
            .is_empty()
    );
    config.execute_batch("DROP TRIGGER reject_audit").unwrap();
    let grant = store
        .issue_memory_share(&members[0], &members, request.clone(), || Ok(15))
        .unwrap();
    assert_eq!(
        store
            .issue_memory_share(&members[0], &members, request, || Ok(16))
            .unwrap(),
        grant
    );
    config.execute_batch(reject_audit).unwrap();
    assert!(matches!(
        store.revoke_memory_share(&members[0], &members, &grant.id, || Ok(17)),
        Err(Error::Storage(_))
    ));
    assert_eq!(
        store
            .read_shared_memory(&members[1], &members, &grant.id, || Ok(18))
            .unwrap()
            .value,
        "audited body"
    );
    config.execute_batch("DROP TRIGGER reject_audit").unwrap();
    store
        .revoke_memory_share(&members[0], &members, &grant.id, || Ok(19))
        .unwrap();
    store
        .revoke_memory_share(&members[0], &members, &grant.id, || Ok(20))
        .unwrap();
    let events = store.memory_share_audit(0).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        (&events[0].operation[..], events[0].timestamp_ms),
        ("issued", 15)
    );
    assert_eq!(
        (&events[1].operation[..], events[1].timestamp_ms),
        ("revoked", 19)
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("audited body")
    );
}

#[test]
fn v11_backup_also_invalidates_grants_before_the_audit_migration() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "private".into(), 10)
        .unwrap();
    let request = draft(&store, &members, "original");
    let grant = store
        .issue_memory_share(&members[0], &members, request, || Ok(15))
        .unwrap();
    drop(store);
    let legacy = Connection::open(&file).unwrap();
    super::remove_memory_embedding_schema(&legacy);
    legacy
        .execute_batch(
            "DROP TABLE shared_model_turns; DROP TABLE memory_share_audit; PRAGMA user_version=11;",
        )
        .unwrap();
    drop(legacy);
    let copy = path.0.join("backup.sqlite");
    assert_eq!(
        reddington::backup::create(&file, &copy)
            .unwrap()
            .schema_version,
        11
    );
    let reopened = SqliteStore::open(&copy).unwrap();
    assert!(reopened.memory_share_audit(0).unwrap().is_empty());
    assert_eq!(
        reopened.read_shared_memory(&members[1], &members, &grant.id, || Ok(20)),
        Err(Error::NotFound)
    );
    assert_eq!(
        path.open()
            .read_shared_memory(&members[1], &members, &grant.id, || Ok(20))
            .unwrap()
            .value,
        "private"
    );
}
