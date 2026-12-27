//! `GET /api/openapi.json`: the OpenAPI document of the routes a program
//! uses (workflows, runs, publications, the published endpoints).
//!
//! The document is a file of the repository, `src/openapi.json`, built into
//! the binary: what a server describes is what that server answers. A smoke
//! test calls every operation in it on a running server and checks each
//! answer against the schema the document gives for it.
//!
//! It lives in `src/` because that is what every build copies: the Docker
//! image and the fixture builds of the tests leave `docs/` out.
use crate::Store;
use axum::Router;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

const DOCUMENT: &str = include_str!("openapi.json");

pub fn routes() -> Router<Store> {
    Router::new().route("/api/openapi.json", get(document))
}

async fn document() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        DOCUMENT,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_is_json_and_names_this_version() {
        let document: serde_json::Value = serde_json::from_str(DOCUMENT).unwrap();
        assert_eq!(document["openapi"], "3.1.0");
        assert_eq!(document["info"]["version"], env!("CARGO_PKG_VERSION"));
        // Every reference points at something the document holds.
        fn walk(value: &serde_json::Value, document: &serde_json::Value) {
            match value {
                serde_json::Value::Object(map) => {
                    if let Some(target) = map.get("$ref").and_then(|target| target.as_str()) {
                        let pointer = target.strip_prefix('#').expect(target);
                        assert!(document.pointer(pointer).is_some(), "{target}");
                    }
                    map.values().for_each(|item| walk(item, document));
                }
                serde_json::Value::Array(items) => {
                    items.iter().for_each(|item| walk(item, document))
                }
                _ => {}
            }
        }
        walk(&document, &document);
        // Each operation has an id of its own and says who may call it.
        let mut ids = std::collections::BTreeSet::new();
        for (path, item) in document["paths"].as_object().unwrap() {
            for (method, operation) in item.as_object().unwrap() {
                let id = operation["operationId"].as_str().expect(path);
                assert!(ids.insert(id.to_owned()), "{id}");
                assert!(operation["security"].is_array(), "{method} {path}");
                assert!(operation["responses"].is_object(), "{method} {path}");
            }
        }
    }
}
