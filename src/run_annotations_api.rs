//! HTTP admission for what people say of a run.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::run_annotations::{AnnotationChange, RunAnnotation};

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/runs/{id}/annotation",
        get(annotation)
            .patch(annotate)
            .layer(DefaultBodyLimit::max(16 * 1024)),
    )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() || !reddington::model::valid_id(access.actor()) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

async fn annotation(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<RunAnnotation>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.run_annotation(id)).await?,
    ))
}

async fn annotate(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    Json(change): Json<AnnotationChange>,
) -> ApiResult<Json<RunAnnotation>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.annotate_run(id, &change)).await?,
    ))
}
