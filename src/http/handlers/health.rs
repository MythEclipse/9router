use laravel::http::Response;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::update;

pub async fn health() -> Json<Value> {
    Json(json!({ "ok": true }))
}

fn version_payload(latest: Option<String>) -> Value {
    let current = env!("CARGO_PKG_VERSION");
    let has_update = latest
        .as_deref()
        .is_some_and(|l| update::compare_semver(l, current) > 0);
    json!({
        "version": current,
        "laravel": laravel::VERSION,
        "currentVersion": current,
        "latestVersion": latest,
        "hasUpdate": has_update,
        "releaseUrl": latest.as_deref().map(update::release_url),
        "updateCommand": "9router update",
    })
}

pub async fn version() -> Json<Value> {
    let latest = update::cached_latest_version(false).await;
    Json(version_payload(latest))
}

pub async fn version_check() -> Json<Value> {
    let latest = update::cached_latest_version(true).await;
    Json(version_payload(latest))
}

pub async fn version_update(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let force = body.get("force").and_then(Value::as_bool).unwrap_or(false);
    let requested_version = body.get("version").and_then(Value::as_str).map(str::to_string);

    let Ok(_guard) = update::UPDATE_LOCK.try_lock() else {
        return Ok(Response::new(Json(json!({
            "success": false,
            "message": "Update already in progress",
        })))
        .with_status(409));
    };

    if std::env::var("APP_ENV")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("testing"))
    {
        return Ok(Response::new(Json(json!({
            "success": false,
            "message": "Self-update is disabled in testing environment",
            "currentVersion": env!("CARGO_PKG_VERSION"),
        }))));
    }

    match update::run(force, requested_version).await {
        Ok(outcome) => {
            if !outcome.updated {
                return Ok(Response::new(Json(json!({
                    "success": false,
                    "message": format!(
                        "Already up to date (v{}); latest is {}",
                        outcome.current_version, outcome.target_tag
                    ),
                    "currentVersion": outcome.current_version,
                    "latestVersion": outcome.target_tag.trim_start_matches('v'),
                }))));
            }

            let skip_relaunch = std::env::var("NINEROUTER_NO_RELAUNCH")
                .ok()
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                || std::path::Path::new("/.dockerenv").exists();

            if !skip_relaunch && let Some(exe) = outcome.installed_path.clone() {
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    if let Err(error) = update::schedule_relaunch(&exe) {
                        tracing::error!("Failed to schedule relaunch after update: {error}");
                    } else {
                        std::process::exit(0);
                    }
                });
            }

            Ok(Response::new(Json(json!({
                "success": true,
                "message": "Update installed. Restarting 9router...",
                "version": outcome.target_tag,
            }))))
        }
        Err(error) => Ok(Response::new(Json(json!({
            "success": false,
            "message": error,
        })))
        .with_status(500)),
    }
}

pub async fn init() -> &'static str {
    "Initialized"
}
