//! Identity and request handling shared by authenticated profile resources.
use crate::identity::{self, Access, Identity};
use crate::{ApiError, Store, db, now_ms};
use axum::Json;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::{HeaderMap, StatusCode, header, request::Parts};
use axum::response::{IntoResponse, Response};
use reddington::model::{Error, Result as StoreResult};
use reddington::profile_scope::ProfileScope;
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::sync::Arc;

pub(crate) type HttpResult<T> = Result<T, Response>;
pub(crate) const PAGE_SIZE: u32 = 20;

pub(crate) struct Caller {
    identity: Arc<Identity>,
    access: Access,
    profile: String,
}

pub(crate) fn clock(access: &Access) -> StoreResult<i64> {
    access.active().then(now_ms).ok_or(Error::Forbidden)
}

fn response_error(access: &Access, error: ApiError) -> Response {
    if access.active() {
        return match error {
            ApiError(Error::Capacity) => (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"error":"capacity","message":"Resource capacity reached"})),
            )
                .into_response(),
            _ => error.into_response(),
        };
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"unauthenticated","message":"Sign in to the local workspace"})),
    )
        .into_response()
}

impl Caller {
    pub(crate) fn new(
        identity: identity::Config,
        access: Access,
        profile: String,
    ) -> HttpResult<Self> {
        if access.profile() != Some(profile.as_str()) {
            return Err(response_error(&access, ApiError(Error::Forbidden)));
        }
        let identity = identity.ok_or_else(|| ApiError(Error::Forbidden).into_response())?;
        Ok(Self {
            identity,
            access,
            profile,
        })
    }

    pub(crate) async fn run<T: Send + 'static>(
        self,
        store: Store,
        operation: impl FnOnce(&mut SqliteStore, ProfileScope<'_>, &Access) -> StoreResult<T>
        + Send
        + 'static,
    ) -> HttpResult<T> {
        let access = self.access.clone();
        let result = db(store, move |store| {
            self.identity
                .with_live_skill_access(&self.access, |access| {
                    let scope = ProfileScope::new(access, &self.profile, self.access.actor())?;
                    operation(store, scope, &self.access)
                })
        })
        .await
        .map_err(|error| response_error(&access, error))?;
        clock(&access).map_err(|error| response_error(&access, ApiError(error)))?;
        Ok(result)
    }
}

pub(crate) struct Operator {
    identity: Arc<Identity>,
    access: Access,
}

impl FromRequestParts<Store> for Operator {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &Store) -> Result<Self, Self::Rejection> {
        let access = parts
            .extensions
            .get::<Access>()
            .filter(|access| access.authenticated_operator())
            .cloned()
            .ok_or(Error::Forbidden)?;
        let identity = parts
            .extensions
            .get::<identity::Config>()
            .cloned()
            .flatten()
            .ok_or(Error::Forbidden)?;
        Ok(Self { identity, access })
    }
}

impl Operator {
    pub(crate) async fn run<T: Send + 'static>(
        self,
        store: Store,
        operation: impl FnOnce(&mut SqliteStore, SkillAccess<'_>, &Access) -> StoreResult<T>
        + Send
        + 'static,
    ) -> HttpResult<T> {
        db(store, move |store| {
            self.identity.with_live_operator(&self.access, |_| {
                operation(
                    store,
                    SkillAccess::Operator(self.access.actor()),
                    &self.access,
                )
            })
        })
        .await
        .map_err(IntoResponse::into_response)
    }
}

pub(crate) async fn body<T: DeserializeOwned>(
    request: Request,
    message: &'static str,
) -> HttpResult<T> {
    let Json(value) = Json::<T>::from_request(request, &())
        .await
        .map_err(|error| {
            (
                error.status(),
                Json(json!({"error":"invalid_input","message":message})),
            )
                .into_response()
        })?;
    Ok(value)
}

pub(crate) fn confirmed_sha256(headers: &HeaderMap, message: &'static str) -> HttpResult<String> {
    headers
        .get(header::IF_MATCH)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix('"')?.strip_suffix('"'))
        .filter(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        })
        .map(str::to_owned)
        .ok_or_else(|| ApiError(Error::Invalid(message.into())).into_response())
}

pub(crate) fn invalid_page(message: &str) -> Response {
    ApiError(Error::Invalid(message.into())).into_response()
}

pub(crate) fn integer<T: std::str::FromStr>(value: &str, message: &str) -> HttpResult<T> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid_page(message));
    }
    value.parse().map_err(|_| invalid_page(message))
}

pub(crate) fn pagination<'a>(
    raw: Option<&'a str>,
    message: &'static str,
) -> HttpResult<(Option<&'a str>, u32)> {
    let mut after = None;
    let mut limit = None;
    if let Some(raw) = raw.filter(|query| !query.is_empty()) {
        for field in raw.split('&') {
            let (name, value) = field.split_once('=').ok_or_else(|| invalid_page(message))?;
            match name {
                "after" if after.is_none() => after = Some(value),
                "limit" if limit.is_none() => limit = Some(integer(value, message)?),
                _ => return Err(invalid_page(message)),
            }
        }
    }
    Ok((after, limit.unwrap_or(PAGE_SIZE)))
}
