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
    let previous = settings::read().await.ok();
    let merged = settings::merge(&patch).await?;

    // For noAuth providers (e.g. OpenCode), the UI edits settings.providerStrategies rather
    // than connection rows. Clear any stale connection-level proxyPoolId across both previous
    // and newly supplied strategy keys (including when a key is removed to reset to Default).
    if let Some(strategies) = patch.get("providerStrategies").and_then(Value::as_object) {
        let mut candidate_ids: std::collections::BTreeSet<&str> = strategies.keys().map(String::as_str).collect();
        if let Some(prev_strats) = previous
            .as_ref()
            .and_then(|s| s.get("providerStrategies"))
            .and_then(Value::as_object)
        {
            for k in prev_strats.keys() {
                candidate_ids.insert(k.as_str());
            }
        }
        let no_auth_ids: Vec<&str> = candidate_ids
            .into_iter()
            .filter(|id| {
                crate::services::gateway::providers::find(id)
                    .is_some_and(crate::services::gateway::providers::no_auth)
            })
            .collect();
        if !no_auth_ids.is_empty()
            && let Ok(connections) = crate::services::storage::providers::list().await
        {
            for conn in connections {
                let prov = conn.get("provider").and_then(Value::as_str).unwrap_or("");
                if !no_auth_ids.contains(&prov) {
                    continue;
                }
                let has_top = conn
                    .get("proxyPoolId")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let has_psd = conn
                    .get("providerSpecificData")
                    .and_then(|d| d.get("proxyPoolId"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if (has_top || has_psd)
                    && let Some(conn_id) = conn.get("id").and_then(Value::as_str)
                {
                    let mut psd = conn
                        .get("providerSpecificData")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    psd.remove("proxyPoolId");
                    let _ = crate::services::storage::providers::update(
                        conn_id,
                        &json!({
                            "proxyPoolId": Value::Null,
                            "providerSpecificData": Value::Object(psd),
                        }),
                    )
                    .await;
                }
            }
        }
    }

    Ok(Json(redact(merged)))
}
