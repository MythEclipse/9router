use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

fn read_changelog() -> String {
    let base_path = laravel::config().app.base_path.join("CHANGELOG.md");
    std::fs::read_to_string(base_path)
        .or_else(|_| std::fs::read_to_string("CHANGELOG.md"))
        .unwrap_or_default()
}

pub async fn index() -> Response {
    let markdown = read_changelog();
    Response::new(markdown)
}

pub async fn api() -> Json<Value> {
    let markdown = read_changelog();
    let entries = markdown
        .lines()
        .filter_map(|line| line.strip_prefix("# "))
        .map(|heading| json!({ "version": heading.trim() }))
        .collect::<Vec<_>>();
    Json(json!({ "entries": entries }))
}
