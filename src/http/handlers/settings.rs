use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::settings;

const PROTECTED_FIELDS: &[&str] = &["password", "jwtSecret", "requireLogin"];

fn redact(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.remove("password");
        map.remove("jwtSecret");
        if let Some(auto_backup) = map.get_mut("autoBackup").and_then(Value::as_object_mut) {
            for key in ["tgBotToken", "ghToken"] {
                if auto_backup.contains_key(key) {
                    auto_backup.remove(key);
                }
            }
        }
    }
    value
}

pub async fn show() -> laravel::Result<Json<Value>> {
    Ok(Json(redact(settings::read().await?)))
}

pub async fn update(request: Request) -> laravel::Result<Json<Value>> {
    let mut patch: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(map) = patch.as_object_mut() {
        for key in PROTECTED_FIELDS {
            map.remove(*key);
        }
    }
    let merged = settings::merge(&patch).await?;
    Ok(Json(redact(merged)))
}
