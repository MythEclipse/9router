use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

pub async fn index() -> Response {
    let markdown = std::fs::read_to_string("CHANGELOG.md").unwrap_or_default();
    Response::new(markdown)
}

pub async fn api() -> Json<Value> {
    let markdown = std::fs::read_to_string("CHANGELOG.md").unwrap_or_default();
    let entries = markdown
        .lines()
        .filter_map(|line| line.strip_prefix("# "))
        .map(|heading| json!({ "version": heading.trim() }))
        .collect::<Vec<_>>();
    Json(json!({ "entries": entries }))
}
