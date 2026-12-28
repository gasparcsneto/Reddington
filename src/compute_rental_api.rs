//! HTTP surface for rented compute. The owner describes a provider; a person
//! approves a price and a time; this server creates the instance, waits for
//! its SSH, opens the session, and destroys the instance when the session
//! ends, retrying until the provider confirms it.
use crate::identity::{self, Access};
use crate::studio_live_api::query_workspace;
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use reddington::compute::{self, Host};
use reddington::compute_rental::{self as rental, Instance, Provider, ProviderDraft, Rental};
use reddington::model::Error;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// Rentals a task of this process is creating or starting right now.
static DRIVING: LazyLock<Mutex<HashSet<i64>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn claim(id: i64) -> bool {
    DRIVING.lock().is_ok_and(|mut set| set.insert(id))
}

fn unclaim(id: i64) {
    if let Ok(mut set) = DRIVING.lock() {
        set.remove(&id);
    }
}

fn driving(id: i64) -> bool {
    DRIVING.lock().is_ok_and(|set| set.contains(&id))
}

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/compute/providers", get(overview).post(save_provider))
        .route("/api/compute/providers/{id}", delete(delete_provider))
        .route("/api/compute/providers/{id}/quote", get(quote))
        .route("/api/compute/rentals", post(approve))
        .route("/api/compute/rentals/{id}/stop", post(stop))
        .route("/api/compute/rentals/{id}/reconcile", post(reconcile))
}

fn operator(access: &Access, identity: &identity::Config) -> Result<String, Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() {
        return Err(Error::Forbidden);
    }
    let actor = access.actor();
    if !reddington::model::valid_id(actor) {
        return Err(Error::Forbidden);
    }
    Ok(actor.to_owned())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

async fn stored<T: Send + 'static>(
    store: &Store,
    work: impl FnOnce(&mut reddington::sqlite::SqliteStore) -> reddington::model::Result<T>
    + Send
    + 'static,
) -> Result<T, Error> {
    db(store.clone(), work).await.map_err(|error| error.0)
}

async fn audit(store: &Store, rental: &Rental, action: &'static str, summary: String) {
    let (workspace, id, provider) = (
        rental.workspace_id.clone(),
        rental.id.to_string(),
        rental.provider_id.clone(),
    );
    let metadata = json!({
        "kind": "compute_rental",
        "label": rental.label,
        "hourly_usd": rental.hourly_usd,
        "minutes": rental.minutes,
    });
    let _ = stored(store, move |store| {
        // The audit table knows no compute entity: it is recorded on its workspace.
        store.record_audit(
            reddington::studio_audit::AuditDraft {
                workspace_id: &workspace,
                entity_type: "workspace",
                entity_id: &id,
                entity_name: &provider,
                action,
                summary: &summary,
                metadata,
            },
            now_ms(),
        )
    })
    .await;
}

async fn overview(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let (providers, rentals) = db(store, move |store| {
        let now = now_ms();
        Ok((
            store.compute_providers(&workspace, now)?,
            store.compute_rentals(&workspace, 30, now)?,
        ))
    })
    .await?;
    Ok(Json(json!({ "providers": providers, "rentals": rentals })))
}

async fn save_provider(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<ProviderDraft>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let provider = db(store, move |store| {
        store.save_compute_provider(&workspace, draft, now_ms())
    })
    .await?;
    Ok(Json(json!(provider)))
}

async fn delete_provider(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let removed = db(store, move |store| {
        store.delete_compute_provider(&workspace, &id, now_ms())
    })
    .await?;
    if !removed {
        return Err(Error::NotFound.into());
    }
    Ok(Json(json!({ "removed": true })))
}

fn minutes_of(query: Option<&str>) -> Option<u32> {
    query?
        .split('&')
        .find_map(|pair| pair.strip_prefix("minutes="))
        .and_then(|value| value.parse().ok())
}

/// What a person is shown before approving: the price for the time asked, the
/// most it can cost, and the ceilings.
async fn quote(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let minutes = minutes_of(query.as_deref());
    let card = db(store, move |store| {
        let provider = store.compute_provider(&workspace, &id, now_ms())?;
        let host = store.compute_host(&workspace, &id)?;
        let minutes = minutes
            .unwrap_or(host.max_minutes)
            .clamp(1, host.max_minutes);
        Ok(rental::approval_card(&provider, minutes))
    })
    .await?;
    Ok(Json(card))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    provider_id: String,
    minutes: u32,
    /// The `max_usd` of the quote the person read. A price that changed since is refused.
    accept_usd: f64,
}

async fn approve(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(body): Json<Approval>,
) -> ApiResult<Json<Value>> {
    let actor = operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    // Keep an accepted approval alive if the HTTP caller disconnects. Claim
    // it before releasing the store lock, so a janitor cannot mistake it for
    // a creation abandoned by a previous server process.
    let task = crate::spawn_as_caller(async move {
        let rented = db(store.clone(), move |store| {
            let now = now_ms();
            let provider = store.compute_provider(&workspace, &body.provider_id, now)?;
            let quoted = rental::worst_cost(&provider, body.minutes);
            if !body.accept_usd.is_finite() || (quoted - body.accept_usd).abs() > 0.005 {
                return Err(Error::Conflict(format!(
                    "the price is ${quoted:.2} now, not the ${:.2} that was approved: read the quote again",
                    body.accept_usd
                )));
            }
            let rented = store.approve_compute_rental(
                &workspace,
                &body.provider_id,
                body.minutes,
                &actor,
                now,
            )?;
            if !claim(rented.id) {
                return Err(Error::Conflict("rental driver already claimed".into()));
            }
            Ok(rented)
        })
        .await?;
        audit(
            &store,
            &rented,
            "create",
            format!(
                "Rental approved: {} min at ${:.4}/h",
                rented.minutes, rented.hourly_usd
            ),
        )
        .await;
        crate::spawn_as_caller(drive(store, rented.id));
        Ok::<_, crate::ApiError>(rented)
    });
    let rented = task
        .await
        .map_err(|_| Error::Storage("rental admission task unavailable".into()))??;
    Ok(Json(json!(rented)))
}

async fn load(store: &Store, id: i64) -> Result<(Rental, Provider, Host), Error> {
    stored(store, move |store| {
        let now = now_ms();
        let rental = store.compute_rental(id, now)?;
        let provider = store.compute_provider(&rental.workspace_id, &rental.provider_id, now)?;
        let host = store.compute_host(&rental.workspace_id, &rental.provider_id)?;
        Ok((rental, provider, host))
    })
    .await
}

/// Creates the instance and opens the session on it. The caller holds the claim.
async fn drive(store: Store, id: i64) {
    if let Err(error) = start(&store, id).await {
        let why = error.to_string();
        let released = stored(&store, move |store| {
            store.release_compute_rental(id, Some(&why), now_ms())
        })
        .await;
        if let Ok(rental) = released {
            audit(
                &store,
                &rental,
                "dismiss",
                format!(
                    "Rental did not start: {}",
                    rental.last_error.as_deref().unwrap_or("")
                ),
            )
            .await;
        }
        settle(&store, id).await;
    }
    unclaim(id);
}

fn refuse(text: impl Into<String>) -> Error {
    Error::Invalid(text.into())
}

async fn start(store: &Store, id: i64) -> Result<(), Error> {
    let (mut rented, provider, host) = load(store, id).await?;
    if rented.status != "creating" {
        return Ok(());
    }
    if rented.instance_id.is_none() {
        let instance = match rental::create(&provider, &rented).await {
            Ok(instance) => instance,
            Err(rental::CreateFailure::Unconfirmed(error)) => return Err(error),
            Err(rental::CreateFailure::Refused(error)) => {
                let why = error.to_string();
                stored(store, move |store| {
                    store.fail_uncreated_rental(id, &why, now_ms())
                })
                .await?;
                return Err(error);
            }
        };
        let stored_id = instance.clone();
        stored(store, move |store| {
            store.set_compute_rental_instance(id, &stored_id)
        })
        .await?;
        rented.instance_id = Some(instance);
    }
    let allowance = provider.manifest.start_minutes();
    let deadline = rented.created_ms + (allowance as i64) * 60_000;
    loop {
        // A person may have stopped it while it was starting.
        let current = stored(store, move |store| store.compute_rental(id, now_ms())).await?;
        if current.status != "creating" {
            return Ok(());
        }
        if now_ms() > deadline {
            return Err(refuse(format!(
                "the instance did not accept SSH within {allowance} min"
            )));
        }
        match rental::status(&provider, &rented).await {
            Ok(Instance::Gone) => {
                return Err(refuse("the provider reports that the instance is gone"));
            }
            Ok(Instance::Ready {
                host: address,
                port,
                hourly_usd,
            }) => {
                if let Some(price) = hourly_usd
                    && price > rented.hourly_usd * 1.001
                {
                    return Err(refuse(format!(
                        "the provider reports ${price:.4}/h, above the ${:.4}/h that was approved",
                        rented.hourly_usd
                    )));
                }
                let (checked, private_allowed) = (address.clone(), provider.allow_private_hosts);
                let allowed = tokio::task::spawn_blocking(move || {
                    rental::address_allowed(&checked, private_allowed)
                })
                .await
                .unwrap_or(false);
                if !allowed {
                    return Err(refuse(
                        "the provider reported an address this server does not connect to",
                    ));
                }
                if let Some(session) = open(store, id, &host, &address, port).await? {
                    audit(
                        store,
                        &rented,
                        "update",
                        format!(
                            "Rented instance ready; session {} open for {} min",
                            session, rented.minutes
                        ),
                    )
                    .await;
                    return Ok(());
                }
            }
            // Not ready yet, or the provider's API did not answer: the deadline bounds both.
            Ok(Instance::Starting(_)) | Err(_) => {}
        }
        tokio::time::sleep(Duration::from_secs(provider.manifest.poll_seconds())).await;
    }
}

/// Pins the key the new machine presents and opens the session, once its SSH
/// answers with the registered user and key. `None` while it does not yet.
async fn open(
    store: &Store,
    id: i64,
    host: &Host,
    address: &str,
    port: u16,
) -> Result<Option<i64>, Error> {
    let Ok(keys) = compute::scan(address, port).await else {
        return Ok(None);
    };
    let key_of = |entry: &Value| entry["host_key"].as_str().map(str::to_owned);
    let Some(key) = keys
        .iter()
        .filter_map(key_of)
        .find(|key| key.starts_with("ssh-ed25519 "))
        .or_else(|| keys.iter().find_map(key_of))
    else {
        return Ok(None);
    };
    let mut machine = host.clone();
    machine.host = address.to_owned();
    machine.port = port;
    machine.host_key = Some(key.clone());
    let Ok(info) = compute::probe(&compute::target(&machine)?).await else {
        return Ok(None);
    };
    let address = address.to_owned();
    let session = stored(store, move |store| {
        store.start_compute_rental(id, &address, port, &key, &info, now_ms())
    })
    .await?;
    Ok(Some(session.id))
}

/// Asks the provider to destroy a rental's instance. `true` once nothing is owed.
pub(crate) async fn settle(store: &Store, id: i64) -> bool {
    let Ok((rented, provider, _)) = load(store, id).await else {
        return false;
    };
    if rented.status != "destroying" {
        return matches!(rented.status.as_str(), "destroyed" | "failed");
    }
    let outcome = match rental::destroy(&provider, &rented).await {
        Ok(true) => None,
        Ok(false) => {
            Some("the provider accepted the destroy but still reports the instance".to_owned())
        }
        Err(error) => Some(error.to_string()),
    };
    match outcome {
        None => {
            let done = stored(store, move |store| {
                let first = store.finish_compute_rental(id, now_ms())?;
                Ok((first, store.compute_rental(id, now_ms())?))
            })
            .await;
            // Two passes can ask at once; the confirmation is recorded once.
            if let Ok((true, done)) = done {
                audit(
                    store,
                    &done,
                    "delete",
                    format!(
                        "Rented instance destroyed; about ${:.2} at the declared price",
                        done.cost_usd
                    ),
                )
                .await;
            }
            true
        }
        Some(error) => {
            let _ = stored(store, move |store| {
                store.note_compute_rental_attempt(id, &error)
            })
            .await;
            false
        }
    }
}

/// A session on a provider's host ended: its instance is destroyed.
pub(crate) async fn after_session(
    store: &Store,
    workspace_id: &str,
    host_id: &str,
) -> Option<Value> {
    let (workspace, host) = (workspace_id.to_owned(), host_id.to_owned());
    let live = stored(store, move |store| {
        let now = now_ms();
        match store.live_compute_rental(&workspace, &host, now)? {
            Some(rented) if rented.status == "running" => {
                Ok(Some(store.release_compute_rental(rented.id, None, now)?))
            }
            other => Ok(other),
        }
    })
    .await
    .ok()??;
    let destroyed = live.status == "destroying" && settle(store, live.id).await;
    Some(json!({
        "id": live.id,
        "label": live.label,
        "destroyed": destroyed,
        "note": if destroyed {
            "the provider confirmed the instance is gone"
        } else {
            "the provider has not confirmed the destroy yet: it is retried until it does; check the provider's console"
        },
    }))
}

async fn stop(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let rented = db(store.clone(), move |store| {
        store.compute_rental(id, now_ms())
    })
    .await?;
    if rented.workspace_id != workspace {
        return Err(Error::NotFound.into());
    }
    match rented.status.as_str() {
        "creating" if rented.instance_id.is_none() && driving(id) => {
            // Stopping now could leave an instance nobody holds the id of.
            return Err(Error::Conflict(
                "the provider is still answering the create call: try again in a few seconds"
                    .into(),
            )
            .into());
        }
        "creating" => {
            db(store.clone(), move |store| {
                store.release_compute_rental(id, Some("stopped by a person"), now_ms())
            })
            .await?;
            settle(&store, id).await;
        }
        "running" => {
            let (scope, host) = (rented.workspace_id.clone(), rented.provider_id.clone());
            let session = db(store.clone(), move |store| {
                store.active_compute_session(&scope, &host)
            })
            .await?;
            match session {
                // Ending the session stops its jobs and destroys the instance.
                Some(session) => {
                    crate::compute_api::finish(&store, session.id, "stopped").await?;
                }
                None => {
                    after_session(&store, &rented.workspace_id, &rented.provider_id).await;
                }
            }
        }
        "destroying" => {
            settle(&store, id).await;
        }
        "unconfirmed" => {
            return Err(Error::Conflict(
                "creation is unconfirmed: check the provider console and reconcile".into(),
            )
            .into());
        }
        _ => return Err(Error::Conflict("this rental already ended".into()).into()),
    }
    let rented = db(store, move |store| store.compute_rental(id, now_ms())).await?;
    Ok(Json(json!(rented)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reconciliation {
    label: String,
    confirmed_absent: bool,
}

async fn reconcile(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    Json(body): Json<Reconciliation>,
) -> ApiResult<Json<Value>> {
    let actor = operator(&access, &identity)?;
    if access.role_name() != "owner" {
        return Err(Error::Forbidden.into());
    }
    if !body.confirmed_absent {
        return Err(Error::Invalid(
            "confirm in the provider console that no instance remains".into(),
        )
        .into());
    }
    let workspace = query_workspace(query.as_deref())?;
    let rented = db(store.clone(), move |store| {
        store.reconcile_compute_rental(&workspace, id, &body.label, &actor, now_ms())
    })
    .await?;
    audit(
        &store,
        &rented,
        "update",
        "Owner attested absence in provider console; no provider confirmation".into(),
    )
    .await;
    Ok(Json(json!(rented)))
}

// A sweep's list can be stale by the time it reaches a row. Recheck it and
// reserve the driver under the same store lock as approval, before recovery.
fn recover_pending_creation(
    store: &mut reddington::sqlite::SqliteStore,
    id: i64,
) -> Result<bool, Error> {
    let rented = store.compute_rental(id, now_ms())?;
    if rented.status != "creating" || !claim(id) {
        return Ok(false);
    }
    if rented.instance_id.is_some() {
        return Ok(true);
    }
    let why = format!(
        "the server stopped before the provider answered the create call: look for `{}` in the provider's console",
        rented.label
    );
    let released = store.release_compute_rental(id, Some(&why), now_ms());
    unclaim(id);
    released?;
    Ok(false)
}

/// One janitor pass: nothing rented outlives its session, and a destroy that
/// was not confirmed is asked for again.
pub(crate) async fn sweep(store: &Store) {
    let open = stored(store, move |store| store.open_compute_rentals(now_ms()))
        .await
        .unwrap_or_default();
    for rented in open {
        let id = rented.id;
        match rented.status.as_str() {
            "creating" => {
                if stored(store, move |store| recover_pending_creation(store, id))
                    .await
                    .unwrap_or(false)
                {
                    tokio::spawn(drive(store.clone(), id));
                }
            }
            // A request is ending its session right now and destroys it itself.
            "running"
                if crate::compute_api::finishing(&rented.workspace_id, &rented.provider_id) => {}
            "running" => {
                let (scope, host) = (rented.workspace_id.clone(), rented.provider_id.clone());
                let active = stored(store, move |store| {
                    Ok(store.active_compute_session(&scope, &host)?.is_some())
                })
                .await
                .unwrap_or(true);
                if !active {
                    after_session(store, &rented.workspace_id, &rented.provider_id).await;
                }
            }
            _ => {
                settle(store, id).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reddington::sqlite::SqliteStore;

    #[test]
    fn creation_recovery_rechecks_state_and_respects_the_driver_claim() {
        let directory = std::env::temp_dir().join(format!(
            "reddington-rental-recovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("store.sqlite");
        {
            let mut store = SqliteStore::open(&path).unwrap();
            let fixture = rusqlite::Connection::open(&path).unwrap();
            fixture
                .execute_batch(
                    "INSERT INTO compute_rentals(id,workspace_id,provider_id,label,instance_id,status,hourly_usd,minutes,approved_by,created_ms,reserve_usd)
                     VALUES (910001,'default','one','one',NULL,'creating',0.6,5,'owner',1,0.07),
                            (910002,'default','two','two','instance-two','running',0.6,5,'owner',1,0.07),
                            (910003,'default','three','three',NULL,'creating',0.6,5,'owner',1,0.07),
                            (910004,'default','four','four','instance-four','creating',0.6,5,'owner',1,0.07);",
                )
                .unwrap();
            drop(fixture);
            assert!(claim(910001));
            assert!(!recover_pending_creation(&mut store, 910001).unwrap());
            assert_eq!(store.compute_rental(910001, 1).unwrap().status, "creating");
            store.fail_uncreated_rental(910001, "refused", 2).unwrap();
            unclaim(910001);
            assert!(!recover_pending_creation(&mut store, 910001).unwrap());
            assert_eq!(store.compute_rental(910001, 2).unwrap().status, "failed");
            // A stale "creating" snapshot must not release a now-running rental.
            assert!(!recover_pending_creation(&mut store, 910002).unwrap());
            assert_eq!(store.compute_rental(910002, 2).unwrap().status, "running");
            assert!(!recover_pending_creation(&mut store, 910003).unwrap());
            assert_eq!(
                store.compute_rental(910003, 2).unwrap().status,
                "unconfirmed"
            );
            assert!(!driving(910003));
            assert!(recover_pending_creation(&mut store, 910004).unwrap());
            assert!(driving(910004));
            assert!(!recover_pending_creation(&mut store, 910004).unwrap());
            unclaim(910004);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}
