//! HTTP admission for the workspace knowledge base.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workspace_knowledge::{
    DocumentDraft, KnowledgeDocument, SearchRequest, SearchResponse,
};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/knowledge/documents",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/knowledge/documents/{id}",
            get(read)
                .delete(remove)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/knowledge/search",
            post(search).layer(DefaultBodyLimit::max(16 * 1024)),
        )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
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
    Ok(())
}

fn workspace_from_query(query: Option<&str>) -> Result<String, Error> {
    crate::studio_live_api::query_workspace(query)
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<KnowledgeDocument>>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_knowledge_documents(&workspace_id)
        })
        .await?,
    ))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<KnowledgeDocument>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.knowledge_document(&id, &workspace_id)
        })
        .await?,
    ))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<DocumentDraft>,
) -> ApiResult<(StatusCode, Json<KnowledgeDocument>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    let document = db(store, move |store| {
        store.ingest_knowledge_document(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(document)))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    db(store, move |store| {
        store.delete_knowledge_document(&id, &workspace_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn search(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    operator(&access, &identity)?;
    if request.workspace_id.is_none() {
        request.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    let workspace_id = request
        .workspace_id
        .clone()
        .unwrap_or_else(|| "default".into());
    Ok(Json(
        db(store, move |store| {
            store.search_knowledge(
                &workspace_id,
                &request.query,
                request.top_k,
                request.tag.as_deref(),
            )
        })
        .await?,
    ))
}
