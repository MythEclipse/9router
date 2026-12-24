use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::settings;

fn redact(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.remove("password");
        map.remove("jwtSecret");
    }
    value
}

pub async fn show() -> laravel::Result<Json<Value>> {
    Ok(Json(redact(settings::read().await?)))
}

pub async fn update(request: Request) -> laravel::Result<Json<Value>> {
    let patch: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let merged = settings::merge(&patch).await?;
    Ok(Json(redact(merged)))
}
