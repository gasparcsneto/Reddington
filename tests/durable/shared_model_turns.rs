use super::Database;
use reddington::memory_sharing::{MemoryMember, MemoryShareRequest, ShareUse};
use reddington::model::Error;
use reddington::model_turns::{
    ModelFinish, ModelOutput, ModelTurnLogin, ModelTurnPolicy, ModelUsage,
};
use reddington::shared_model_turns::{SharedTurnAdmission, SharedTurnLogin, SharedTurnRequest};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;

fn members() -> [MemoryMember; 3] {
    [
        ("source", "alpha"),
        ("recipient", "beta"),
        ("neighbor", "beta"),
    ]
    .map(|(principal, profile)| MemoryMember {
        principal: principal.into(),
        profile: profile.into(),
        affiliation: format!("{principal}-current"),
    })
}

fn login<'a>(
    members: &'a [MemoryMember],
    recipient: usize,
    nonce: &'a [u8; 32],
) -> SharedTurnLogin<'a> {
    let profile = members[recipient].profile.as_str();
    SharedTurnLogin {
        model: ModelTurnLogin {
            access: SkillAccess::Profile(profile),
            profile,
            scope_nonce: nonce,
        },
        recipient: &members[recipient],
        configured: members,
    }
}

fn grant(
    store: &mut SqliteStore,
    members: &[MemoryMember],
    usage: ShareUse,
    key: &str,
    expires_ms: i64,
) -> String {
    let source = store
        .shareable_memory(&members[0], members, "note", 11)
        .unwrap();
    store
        .issue_memory_share(
            &members[0],
            members,
            MemoryShareRequest {
                key: "note".into(),
                revision: source.revision,
                recipient: members[1].clone(),
                usage,
                expires_ms,
                request_key: key.into(),
            },
            || Ok(12),
        )
        .unwrap()
        .id
}

fn request(grant_id: &str, request_key: &str) -> SharedTurnRequest {
    SharedTurnRequest {
        request_key: request_key.into(),
        input: "transient prompt".into(),
        grant_id: grant_id.into(),
    }
}

fn policy(slot_reserved: bool) -> ModelTurnPolicy<'static> {
    ModelTurnPolicy {
        config_id: "local",
        granted: true,
        slot_reserved,
    }
}

fn output() -> ModelOutput {
    ModelOutput {
        text: "transient output".into(),
        finish: ModelFinish::Stop,
        usage: Some(ModelUsage {
            prompt_tokens: Some(10),
            completion_tokens: Some(2),
        }),
    }
}

#[test]
fn admission_requires_turn_scope_and_limits_completion_to_the_shared_deadline() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "private source".into(), 10)
        .unwrap();
    let read = grant(&mut store, &members, ShareUse::Read, "read", 100);
    let turn = grant(
        &mut store,
        &members,
        ShareUse::ReadAndLocalTurn,
        "turn",
        100,
    );
    let recipient = login(&members, 1, &[1; 32]);
    let neighbor = login(&members, 2, &[2; 32]);
    assert!(matches!(
        store.admit_shared_model_turn(
            &recipient,
            "session",
            request(&read, "key"),
            policy(true),
            || Ok(20)
        ),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.admit_shared_model_turn(
            &neighbor,
            "session",
            request(&turn, "key"),
            policy(true),
            || Ok(20)
        ),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.admit_shared_model_turn(
            &recipient,
            "session",
            request(&turn, "key"),
            policy(false),
            || Ok(20)
        ),
        Err(Error::Capacity)
    ));
    let SharedTurnAdmission::Admitted(dispatch) = store
        .admit_shared_model_turn(
            &recipient,
            "session",
            request(&turn, "key"),
            policy(true),
            || Ok(20),
        )
        .unwrap()
    else {
        panic!("expected a new attempt")
    };
    assert_eq!(dispatch.memory.value, "private source");
    assert_eq!(dispatch.receipt.deadline_ms, 100);
    assert_eq!(dispatch.receipt.provenance.owner, "alpha");
    assert_eq!(
        store.complete_shared_model_turn(&recipient, dispatch.receipt.id, output(), || Ok(100)),
        Err(Error::StaleLease)
    );
    assert!(matches!(
        store.admit_shared_model_turn(
            &recipient,
            "session",
            request(&turn, "fresh"),
            policy(true),
            || Ok(100)
        ),
        Err(Error::NotFound)
    ));
    assert_eq!(store.recover_shared_model_turns(100).unwrap(), 1);
    assert_eq!(
        store
            .shared_model_turn(&recipient, "session", "key")
            .unwrap()
            .state,
        "interrupted"
    );
}

#[test]
fn completed_receipt_is_metadata_only_and_replay_is_bound_to_affiliation() {
    let path = Database::new();
    let mut store = path.open();
    let members = members();
    store
        .remember("alpha", "note", "private source".into(), 10)
        .unwrap();
    let turn = grant(
        &mut store,
        &members,
        ShareUse::ReadAndLocalTurn,
        "turn",
        100,
    );
    let recipient = login(&members, 1, &[1; 32]);
    let later_login = login(&members, 1, &[3; 32]);
    let SharedTurnAdmission::Admitted(dispatch) = store
        .admit_shared_model_turn(
            &recipient,
            "session",
            request(&turn, "key"),
            policy(true),
            || Ok(20),
        )
        .unwrap()
    else {
        panic!("expected a new attempt")
    };
    assert_eq!(
        store.complete_shared_model_turn(&later_login, dispatch.receipt.id, output(), || Ok(21)),
        Err(Error::StaleLease)
    );
    store
        .complete_shared_model_turn(&recipient, dispatch.receipt.id, output(), || Ok(22))
        .unwrap();
    let receipt = store
        .shared_model_turn(&later_login, "session", "key")
        .unwrap();
    let encoded = serde_json::to_string(&receipt).unwrap();
    assert_eq!(
        receipt
            .completion
            .as_ref()
            .unwrap()
            .usage
            .unwrap()
            .completion_tokens,
        Some(2)
    );
    for transient in ["private source", "transient prompt", "transient output"] {
        assert!(!encoded.contains(transient));
    }
    let conn = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let saved: String = conn
        .query_row(
            "SELECT provenance||completion FROM shared_model_turns",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!saved.contains("transient output") && !saved.contains("private source"));
    assert_eq!(
        store.model_turn(SkillAccess::Profile("beta"), "beta", "session", "key"),
        Err(Error::NotFound)
    );
    assert_eq!(
        store.shared_model_turn(&login(&members, 2, &[2; 32]), "session", "key"),
        Err(Error::NotFound)
    );
    let mut changed = members.clone();
    changed[1].affiliation = "rotated".into();
    assert_eq!(
        store.shared_model_turn(&login(&changed, 1, &[3; 32]), "session", "key"),
        Err(Error::NotFound)
    );
    store
        .revoke_memory_share(&members[0], &members, &turn, || Ok(24))
        .unwrap();
    let SharedTurnAdmission::Existing(replay) = store
        .admit_shared_model_turn(
            &later_login,
            "session",
            request(&turn, "key"),
            policy(false),
            || Ok(25),
        )
        .unwrap()
    else {
        panic!("expected a historical receipt")
    };
    assert_eq!(receipt, replay);
    let different = SharedTurnRequest {
        input: "different".into(),
        ..request(&turn, "key")
    };
    assert!(matches!(
        store.admit_shared_model_turn(&later_login, "session", different, policy(true), || Ok(25)),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.admit_shared_model_turn(
            &later_login,
            "session",
            request(&turn, "fresh"),
            policy(true),
            || Ok(25)
        ),
        Err(Error::NotFound)
    ));
}
