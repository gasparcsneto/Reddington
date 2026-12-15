//! Authenticated semantic memory search and local background indexing.
use crate::identity::{self, Access, Identity};
use crate::{ApiError, Store, db, now_ms, provided_search_field};
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::memory_embedding_runtime::{EmbeddingError, LocalEmbeddingRuntime};
use reddington::memory_embeddings::{MemoryEmbeddingModel, MemorySemanticPage};
use reddington::model::{Error, Result as StoreResult};
use reddington::sqlite::SqliteStore;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub type Config = Option<Arc<LocalEmbeddingRuntime>>;
const ARCHIVE: &str = "REDDINGTON_MEMORY_EMBEDDING_ARCHIVE";
const WEIGHTS: &str = "REDDINGTON_MEMORY_EMBEDDING_GGUF";
const PROFILES: &str = "REDDINGTON_MEMORY_EMBEDDING_PROFILES";
const INDEX_PAUSE: Duration = Duration::from_millis(750);

pub async fn load(
    identity: Option<&Identity>,
    store: &mut SqliteStore,
) -> Result<(Config, Vec<MemoryEmbeddingModel>), Box<dyn std::error::Error>> {
    let archive = std::env::var_os(ARCHIVE);
    let weights = std::env::var_os(WEIGHTS);
    let profiles = std::env::var_os(PROFILES);
    let (archive, weights, profiles) = match (archive, weights, profiles) {
        (None, None, None) => {
            store.retain_memory_embedding_profiles(&BTreeSet::new())?;
            return Ok((None, Vec::new()));
        }
        (Some(archive), Some(weights), Some(profiles)) => (archive, weights, profiles),
        _ => return Err("provide all three local memory embedding environment settings".into()),
    };
    let identity = identity.ok_or("local memory embedding requires authenticated profiles")?;
    let configured = identity.configured_profiles();
    let mut selected = BTreeSet::new();
    for profile in profiles
        .to_str()
        .ok_or("invalid memory embedding profile list")?
        .split(',')
        .map(str::trim)
    {
        if !configured.contains(&profile) || !selected.insert(profile.to_owned()) {
            return Err(
                "memory embedding profiles must name distinct authenticated profiles".into(),
            );
        }
    }
    store.retain_memory_embedding_profiles(&selected)?;
    let runtime =
        LocalEmbeddingRuntime::open(&PathBuf::from(archive), &PathBuf::from(weights), selected);
    if let Ok(runtime) = runtime {
        match runtime.enable_profiles(store).await {
            Ok(models) => return Ok((Some(Arc::new(runtime)), models)),
            Err(EmbeddingError::Store(error)) => return Err(error.into()),
            Err(_) => {}
        }
    }
    eprintln!("local memory embedding is unavailable");
    Ok((None, Vec::new()))
}

pub async fn index(
    store: Store,
    runtime: Arc<LocalEmbeddingRuntime>,
    models: Vec<MemoryEmbeddingModel>,
) {
    loop {
        for model in &models {
            let selected = model.clone();
            let provider = runtime.clone();
            if let Ok(Ok(Some(job))) = db(store.clone(), move |s| {
                Ok(provider.begin_index(s, &selected, || Ok(now_ms())))
            })
            .await
            {
                let outcome = runtime.compute_index(job).await;
                let result = db(store.clone(), move |s| {
                    Ok(outcome.publish(s, || Ok(now_ms())))
                })
                .await;
                match result {
                    Ok(Err(EmbeddingError::Artifact | EmbeddingError::Isolation)) => {
                        eprintln!("local memory index suspended until the model is verified again");
                        return;
                    }
                    Err(_) | Ok(Err(EmbeddingError::Store(Error::Storage(_)))) => {
                        eprintln!("local memory index storage operation failed");
                    }
                    _ => {}
                }
                // Leave a window for interactive lookups between document requests.
                tokio::time::sleep(INDEX_PAUSE).await;
            }
        }
        tokio::time::sleep(INDEX_PAUSE).await;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    #[serde(default, deserialize_with = "provided_search_field")]
    limit: Option<i64>,
}

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/memory-semantic-search/{profile}",
        post(search).layer(DefaultBodyLimit::max(4 * 1024)),
    )
}

fn error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    (status, Json(json!({"error": code, "message": message}))).into_response()
}

fn unavailable() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "semantic_unavailable",
        "Local semantic search is unavailable",
    )
}

fn ended_session() -> Response {
    error(
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        "Sign in to the local workspace",
    )
}

fn provider_error(failure: EmbeddingError) -> Response {
    match failure {
        EmbeddingError::Busy => error(
            StatusCode::TOO_MANY_REQUESTS,
            "semantic_busy",
            "Local semantic search is busy",
        ),
        EmbeddingError::Timeout => error(
            StatusCode::GATEWAY_TIMEOUT,
            "semantic_timeout",
            "Local semantic search timed out",
        ),
        EmbeddingError::ContextLimit => error(
            StatusCode::BAD_REQUEST,
            "semantic_context_limit",
            "Semantic query exceeds the local model context",
        ),
        EmbeddingError::InvalidInput => error(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid semantic query",
        ),
        EmbeddingError::Store(error) => ApiError(error).into_response(),
        _ => unavailable(),
    }
}

fn auth_error(access: &Access, failure: ApiError) -> Response {
    if !access.active() {
        return ended_session();
    }
    match failure.0 {
        Error::NotFound => unavailable(),
        Error::Conflict(_) => error(
            StatusCode::CONFLICT,
            "semantic_index_changed",
            "Local semantic index changed during the search",
        ),
        _ => failure.into_response(),
    }
}

fn with_owner<T>(
    identity: &Identity,
    access: &Access,
    profile: &str,
    action: impl FnOnce() -> StoreResult<T>,
) -> StoreResult<T> {
    identity.with_live_model_login(access, profile, |_| action())
}

async fn wait_for_revocation(access: &Access) {
    while access.active() {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn search(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Extension(runtime): Extension<Config>,
    Path(profile): Path<String>,
    request: Request,
) -> Result<Json<MemorySemanticPage>, Response> {
    let identity = identity.ok_or_else(|| ApiError(Error::Forbidden).into_response())?;
    with_owner(&identity, &access, &profile, || Ok(()))
        .map_err(|err| auth_error(&access, ApiError(err)))?;
    let Json(input) = Json::<Search>::from_request(request, &())
        .await
        .map_err(|rejection| {
            error(
                rejection.status(),
                "invalid_search_request",
                "Invalid semantic search request",
            )
        })?;
    let limit = input.limit.unwrap_or(10);
    if !(1..=16).contains(&limit)
        || input.query.len() > 256
        || input.query.contains('\0')
        || input
            .query
            .trim_matches([' ', '\t', '\r', '\n', '\x0b', '\x0c'])
            .is_empty()
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid semantic search query or limit",
        ));
    }
    let runtime = runtime
        .filter(|runtime| runtime.allows_profile(&profile))
        .ok_or_else(unavailable)?;
    let captured = {
        let (identity, admitted_access, profile) =
            (identity.clone(), access.clone(), profile.clone());
        db(store.clone(), move |s| {
            with_owner(&identity, &admitted_access, &profile, || {
                s.memory_embedding_model(&profile)?.ok_or(Error::NotFound)
            })
        })
        .await
        .map_err(|err| auth_error(&access, err))?
    };
    let output = tokio::select! {
        biased;
        () = wait_for_revocation(&access) => return Err(ended_session()),
        output = runtime.query(&captured, &input.query) => output,
    };
    // Recheck even when the provider failed, so a revoked session receives no provider state.
    with_owner(&identity, &access, &profile, || Ok(()))
        .map_err(|err| auth_error(&access, ApiError(err)))?;
    let output = output.map_err(provider_error)?;
    let current_access = access.clone();
    let page = db(store, move |s| {
        with_owner(&identity, &current_access, &profile, || {
            s.rank_memory_embeddings(&captured, &output.vector, limit as usize, || {
                current_access.active().then(now_ms).ok_or(Error::Forbidden)
            })
        })
    })
    .await
    .map_err(|err| auth_error(&access, err))?;
    if !access.active() {
        return Err(ended_session());
    }
    Ok(Json(page))
}
