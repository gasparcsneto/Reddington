//! HTTP admission for visual run-to-run comparison.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{RawQuery, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::run_compare::RunCompareReport;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/runs/compare", get(compare_runs))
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

fn query_i64(query: Option<&str>, key: &str) -> Result<i64, Error> {
    let query = query.ok_or_else(|| Error::Invalid(format!("missing {key}")))?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        if parts.next() == Some(key) {
            return parts
                .next()
                .unwrap_or("")
                .parse()
                .map_err(|_| Error::Invalid(format!("invalid {key}")));
        }
    }
    Err(Error::Invalid(format!("missing {key}")))
}

async fn compare_runs(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<RunCompareReport>> {
    operator(&access, &identity)?;
    let run_a = query_i64(query.as_deref(), "run_a")?;
    let run_b = query_i64(query.as_deref(), "run_b")?;
    Ok(Json(
        db(store, move |store| store.compare_runs(run_a, run_b)).await?,
    ))
}
