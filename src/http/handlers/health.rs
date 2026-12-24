use laravel::prelude::*;
use serde_json::{Value, json};

pub async fn health() -> Json<Value> {
    Json(json!({ "ok": true }))
}

pub async fn version() -> Json<Value> {
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "laravel": laravel::VERSION,
    }))
}

pub async fn init() -> &'static str {
    "Initialized"
}
