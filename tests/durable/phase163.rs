//! The idempotency keys of a published endpoint are its own. The run API
//! and the endpoint cannot name each other's runs, in either direction, and
//! a key names a run only for the publication, and the sign-in, that
//! admitted it.
use super::Database;
use reddington::model::{Error, Payload, Publication, StartRun};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::published_apps::{
    PublishDraft, PublishedApp, idempotency_domain, is_published_key, published_idempotency_key,
};
use reddington::sqlite::SqliteStore;
use serde_json::json;

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

fn save(store: &mut SqliteStore, id: &str) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(json!({"schema_version": 1, "id": id, "name": id,
                "nodes": [{"id": "start", "kind": "manual"},
                    {"id": "mark", "kind": "set", "fields": {"marked": true}}],
                "edges": [{"from": "start", "to": "mark"}]}))
            .unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn draft(slug: &str, auth: Option<&str>) -> PublishDraft {
    serde_json::from_value(json!({"slug": slug, "title": slug, "auth_env_var": auth})).unwrap()
}

fn input(order: i64) -> Payload {
    serde_json::from_value(json!({"order": order})).unwrap()
}

/// A request to the published endpoint: the run and whether it was there already.
fn call(
    store: &mut SqliteStore,
    app: &PublishedApp,
    key: &str,
    order: i64,
    now: i64,
) -> (i64, bool) {
    let admission = store
        .submit_published_request(app, input(order), now, "api", Some(key))
        .unwrap();
    (admission.run_id, admission.reused)
}

/// A request to the run API with the operator's own key.
fn operate(
    store: &mut SqliteStore,
    workflow: &str,
    key: &str,
    order: i64,
    now: i64,
) -> reddington::model::Result<(i64, bool)> {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: workflow.into(),
                revision: None,
                idempotency_key: Some(key.into()),
                input: input(order),
            },
            now,
        )
        .map(|admission| (admission.run_id, admission.reused))
}

fn kept(path: &Database, run: i64) -> (Option<String>, Option<String>) {
    raw(path)
        .query_row(
            "SELECT idempotency_key, idempotency_domain FROM runs WHERE id=?1",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn runs(path: &Database) -> i64 {
    raw(path)
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn the_run_api_and_a_published_endpoint_cannot_name_each_others_runs() {
    let path = Database::new();
    let mut store = path.open();
    save(&mut store, "orders");
    let app = store
        .publish_workflow_app("orders", draft("orders", None), 10)
        .unwrap();

    let (published, reused) = call(&mut store, &app, "req-1", 7, 20);
    assert!(!reused);
    assert_eq!(call(&mut store, &app, "req-1", 7, 21), (published, true));
    let (stored, domain) = kept(&path, published);
    let stored = stored.unwrap();
    assert_eq!(stored, published_idempotency_key(&app, "req-1").unwrap());
    assert_eq!(domain.as_deref(), Some(idempotency_domain(&app).as_str()));
    // What is stored is not an id, so no key of the run API is ever this text.
    assert!(is_published_key(&stored) && !reddington::model::valid_id(&stored));
    assert!(!stored.contains("req-1"));

    // The operator sends the endpoint's stored key, read from the database: refused, nothing reused.
    let refused = operate(&mut store, "orders", &stored, 7, 30);
    assert!(
        matches!(&refused, Err(Error::Invalid(reason)) if reason.contains("idempotency key")),
        "{refused:?}"
    );
    // The operator sends the caller's own text: another run, in the run API's own space.
    let (operated, reused) = operate(&mut store, "orders", "req-1", 7, 31).unwrap();
    assert!(!reused && operated != published);
    assert_eq!(kept(&path, operated), (Some("req-1".into()), None));
    assert_eq!(
        operate(&mut store, "orders", "req-1", 7, 32).unwrap(),
        (operated, true)
    );
    // And the endpoint still answers its own key with its own run.
    assert_eq!(call(&mut store, &app, "req-1", 7, 33), (published, true));

    // The other way: a key the operator used first is not the endpoint's run.
    let (first, _) = operate(&mut store, "orders", "req-2", 8, 40).unwrap();
    let (second, reused) = call(&mut store, &app, "req-2", 8, 41);
    assert!(!reused && second != first);
    // A key of the shape this endpoint stored before the domains were told
    // apart (`pub-` and hex) is an ordinary key of the run API and nothing else.
    let old = format!("pub-{}", "ab".repeat(20));
    let (legacy, _) = operate(&mut store, "orders", &old, 9, 50).unwrap();
    let (fresh, reused) = call(&mut store, &app, &old, 9, 51);
    assert!(!reused && fresh != legacy);
    // Three of the endpoint's, three of the run API's.
    assert_eq!(runs(&path), 6);
}

#[test]
fn a_run_another_way_admitted_under_the_same_stored_text_is_never_the_answer() {
    let path = Database::new();
    let mut store = path.open();
    save(&mut store, "orders");
    let app = store
        .publish_workflow_app("orders", draft("orders", None), 10)
        .unwrap();
    let stored = published_idempotency_key(&app, "req-1").unwrap();
    // A row written by hand, as an older build or a restore could leave it:
    // the endpoint's stored text, held by no publication.
    let (planted, _) = operate(&mut store, "orders", "planted", 7, 20).unwrap();
    raw(&path)
        .execute(
            "UPDATE runs SET idempotency_key=?2 WHERE id=?1",
            rusqlite::params![planted, stored],
        )
        .unwrap();
    let refused = store.submit_published_request(&app, input(7), 30, "api", Some("req-1"));
    assert!(
        matches!(&refused, Err(Error::Conflict(reason)) if reason.contains("started another way")),
        "{refused:?}"
    );
    // The same text held for another publication is not the answer either.
    raw(&path)
        .execute(
            "UPDATE runs SET idempotency_domain='published:app-other:1' WHERE id=?1",
            [planted],
        )
        .unwrap();
    let refused = store.submit_published_request(&app, input(7), 31, "api", Some("req-1"));
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    assert_eq!(runs(&path), 1);
    // Another key of the same caller is served as usual.
    assert!(!call(&mut store, &app, "req-2", 7, 32).1);
}

#[test]
fn a_key_names_a_run_for_the_publication_and_sign_in_that_admitted_it() {
    let path = Database::new();
    let mut store = path.open();
    save(&mut store, "orders");
    save(&mut store, "refunds");
    let orders = store
        .publish_workflow_app("orders", draft("orders", None), 10)
        .unwrap();
    let refunds = store
        .publish_workflow_app("refunds", draft("refunds", None), 10)
        .unwrap();
    let (first, _) = call(&mut store, &orders, "req-1", 7, 20);
    // Another publication: the same key is its own.
    let (other, reused) = call(&mut store, &refunds, "req-1", 7, 21);
    assert!(!reused && other != first);

    // Renamed, described anew, switched off and on: the same publication, the same run.
    let renamed = store
        .publish_workflow_app("orders", draft("orders-v2", None), 30)
        .unwrap();
    assert_eq!(idempotency_domain(&renamed), idempotency_domain(&orders));
    assert_eq!(call(&mut store, &renamed, "req-1", 7, 31), (first, true));
    store
        .unpublish_workflow_app("orders", "default", 32)
        .unwrap();
    let back = store
        .publish_workflow_app("orders", draft("orders-v2", None), 33)
        .unwrap();
    assert_eq!(call(&mut store, &back, "req-1", 7, 34), (first, true));
    // The same key with another input is refused, as before.
    let other_input = store.submit_published_request(&back, input(8), 35, "api", Some("req-1"));
    assert!(
        matches!(other_input, Err(Error::Conflict(_))),
        "{other_input:?}"
    );

    // The endpoint now asks for a sign-in: what was admitted without one is not answered.
    let signed = store
        .publish_workflow_app("orders", draft("orders-v2", Some("ORDERS_APP_TOKEN")), 40)
        .unwrap();
    let (after, reused) = call(&mut store, &signed, "req-1", 7, 41);
    assert!(!reused && after != first);
    assert_eq!(call(&mut store, &signed, "req-1", 7, 42), (after, true));
    // Another variable is another sign-in; back to the first one, its run is there.
    let moved = store
        .publish_workflow_app("orders", draft("orders-v2", Some("ORDERS_NEW_TOKEN")), 50)
        .unwrap();
    assert!(!call(&mut store, &moved, "req-1", 7, 51).1);
    let again = store
        .publish_workflow_app("orders", draft("orders-v2", Some("ORDERS_APP_TOKEN")), 60)
        .unwrap();
    assert_eq!(call(&mut store, &again, "req-1", 7, 61), (after, true));

    // Removed and published again under the same slug: another publication.
    raw(&path)
        .execute("DELETE FROM published_apps WHERE workflow_id='refunds'", [])
        .unwrap();
    let remade = store
        .publish_workflow_app("refunds", draft("refunds", None), 70)
        .unwrap();
    assert_eq!(remade.id, refunds.id);
    assert_ne!(idempotency_domain(&remade), idempotency_domain(&refunds));
    let (anew, reused) = call(&mut store, &remade, "req-1", 7, 71);
    assert!(!reused && anew != other);
}

#[test]
fn requests_at_the_same_time_under_one_key_start_one_run() {
    let path = Database::new();
    {
        let mut store = path.open();
        save(&mut store, "orders");
        store
            .publish_workflow_app("orders", draft("orders", None), 10)
            .unwrap();
    }
    // Each caller has its own connection to the same file, as two server
    // processes would; half of them are the run API using the same text.
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
    let folder = path.0.clone();
    let callers: Vec<_> = (0..12)
        .map(|number| {
            let barrier = barrier.clone();
            let folder = folder.clone();
            std::thread::spawn(move || {
                let mut store = SqliteStore::open(folder.join("ledger.sqlite")).unwrap();
                let app = store
                    .published_app_for_workflow("orders", "default")
                    .unwrap();
                barrier.wait();
                if number % 2 == 0 {
                    let admission = store
                        .submit_published_request(&app, input(7), 100 + number, "api", Some("same"))
                        .unwrap();
                    ("published", admission.run_id, admission.reused)
                } else {
                    let (run, reused) =
                        operate(&mut store, "orders", "same", 7, 100 + number).unwrap();
                    ("operator", run, reused)
                }
            })
        })
        .collect();
    let results: Vec<_> = callers
        .into_iter()
        .map(|caller| caller.join().unwrap())
        .collect();
    for way in ["published", "operator"] {
        let of_way: Vec<_> = results.iter().filter(|result| result.0 == way).collect();
        assert_eq!(of_way.len(), 6);
        // One run for the six of them, started by exactly one.
        assert!(
            of_way.iter().all(|result| result.1 == of_way[0].1),
            "{results:?}"
        );
        assert_eq!(
            of_way.iter().filter(|result| !result.2).count(),
            1,
            "{results:?}"
        );
    }
    let published = results
        .iter()
        .find(|result| result.0 == "published")
        .unwrap()
        .1;
    let operated = results
        .iter()
        .find(|result| result.0 == "operator")
        .unwrap()
        .1;
    assert_ne!(published, operated);
    assert_eq!(runs(&path), 2);
}

#[test]
fn a_database_from_before_the_column_gets_it_and_its_keys_stay_the_run_apis() {
    let path = Database::new();
    let run = {
        let mut store = path.open();
        save(&mut store, "orders");
        operate(&mut store, "orders", "kept", 7, 20).unwrap().0
    };
    raw(&path)
        .execute_batch("ALTER TABLE runs DROP COLUMN idempotency_domain;")
        .unwrap();
    let mut store = path.open();
    assert_eq!(kept(&path, run), (Some("kept".into()), None));
    assert_eq!(
        operate(&mut store, "orders", "kept", 7, 30).unwrap(),
        (run, true)
    );
    // Opened once more, nothing is added twice.
    drop(store);
    let mut store = path.open();
    let app = store
        .publish_workflow_app("orders", draft("orders", None), 40)
        .unwrap();
    assert!(!call(&mut store, &app, "kept", 7, 41).1);
}
