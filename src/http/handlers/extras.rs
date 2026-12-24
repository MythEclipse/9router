use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::services::gateway::{providers, translator};
use crate::services::storage::{kv, now_iso, settings};

fn object_or_empty(settings: &Value, key: &str) -> Value {
    settings.get(key).cloned().unwrap_or_else(|| json!({}))
}

async fn store_setting(key: &str, value: Value) -> laravel::Result<Value> {
    let mut current = settings::read().await?;
    if let Some(map) = current.as_object_mut() {
        map.insert(key.to_string(), value.clone());
    }
    settings::write(&current).await?;
    Ok(value)
}

async fn merge_setting(key: &str, patch: Value) -> laravel::Result<Value> {
    let mut current = settings::read().await?;
    let mut merged = current.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(map) = patch.as_object() {
        for (k, v) in map {
            merged.insert(k.clone(), v.clone());
        }
    }
    let value = Value::Object(merged);
    if let Some(map) = current.as_object_mut() {
        map.insert(key.to_string(), value.clone());
    }
    settings::write(&current).await?;
    Ok(value)
}

const CLI_TOOLS: &[(&str, &str)] = &[
    ("claude", "Claude Code"),
    ("codex", "Codex CLI"),
    ("gemini", "Gemini CLI"),
    ("cursor", "Cursor"),
    ("opencode", "OpenCode"),
    ("qwen", "Qwen Code"),
    ("iflow", "iFlow"),
    ("grok", "Grok CLI"),
];

/// `GET /api/cli-tools` — configured coding CLI tools.
pub async fn cli_tools_index() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let stored = settings
        .get("cliTools")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let tools: Vec<Value> = CLI_TOOLS
        .iter()
        .map(|(id, name)| {
            let config = stored.get(*id).cloned().unwrap_or_else(|| json!({}));
            json!({
                "id": id,
                "name": name,
                "configured": config.get("baseUrl").and_then(Value::as_str).is_some(),
                "config": config,
            })
        })
        .collect();
    Ok(Json(json!({ "tools": tools })))
}

/// `POST /api/cli-tools/{tool}/configure` — store a tool's gateway endpoint.
pub async fn cli_tool_configure(Params(tool): Params<String>, request: Request) -> laravel::Result<Response> {
    if !CLI_TOOLS.iter().any(|(id, _)| *id == tool) {
        return Ok(Response::new(Json(json!({ "error": "Unknown CLI tool" }))).with_status(404));
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut current = settings::read().await?;
    let mut tools = current
        .get("cliTools")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut entry = tools.get(&tool).and_then(Value::as_object).cloned().unwrap_or_default();
    for (k, v) in body.as_object().into_iter().flatten() {
        entry.insert(k.clone(), v.clone());
    }
    entry
        .entry("baseUrl")
        .or_insert_with(|| json!("http://127.0.0.1:20128/v1"));
    entry.entry("updatedAt").or_insert_with(|| json!(now_iso()));
    let value = Value::Object(entry);
    tools.insert(tool.clone(), value.clone());
    if let Some(map) = current.as_object_mut() {
        map.insert("cliTools".into(), Value::Object(tools));
    }
    settings::write(&current).await?;
    Ok(Response::new(Json(json!({ "tool": tool, "config": value }))))
}

/// `GET /api/cli-tools/{tool}/config` — generated config snippet for a tool.
pub async fn cli_tool_config(Params(tool): Params<String>) -> laravel::Result<Response> {
    let Some((id, name)) = CLI_TOOLS.iter().find(|(id, _)| *id == tool) else {
        return Ok(Response::new(Json(json!({ "error": "Unknown CLI tool" }))).with_status(404));
    };
    let settings = settings::read().await?;
    let config = settings
        .get("cliTools")
        .and_then(|tools| tools.get(&tool))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let base_url = config
        .get("baseUrl")
        .and_then(Value::as_str)
        .unwrap_or("http://127.0.0.1:20128/v1");
    let env_var = match *id {
        "claude" => "ANTHROPIC_BASE_URL",
        "gemini" => "GEMINI_API_BASE",
        _ => "OPENAI_BASE_URL",
    };
    Ok(Response::new(Json(json!({
        "id": id,
        "name": name,
        "env": { env_var: base_url },
        "config": config,
    }))))
}

/// `GET /api/cloud/status` and `/api/cloud/sync`.
pub async fn cloud_status() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    Ok(Json(json!({ "cloud": object_or_empty(&settings, "cloudSync") })))
}

pub async fn cloud_sync(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut state = merge_setting("cloudSync", body).await?;
    if let Some(map) = state.as_object_mut() {
        map.insert("lastSyncAt".into(), json!(now_iso()));
    }
    store_setting("cloudSync", state.clone()).await?;
    Ok(Json(json!({ "ok": true, "cloud": state })))
}

/// `GET /api/tunnel/status`, `POST /api/tunnel/start`, `POST /api/tunnel/stop`.
pub async fn tunnel_status() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    Ok(Json(json!({ "tunnel": object_or_empty(&settings, "tunnel") })))
}

pub async fn tunnel_start(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut state = merge_setting("tunnel", body).await?;
    if let Some(map) = state.as_object_mut() {
        map.insert("running".into(), json!(true));
        map.insert("startedAt".into(), json!(now_iso()));
    }
    store_setting("tunnel", state.clone()).await?;
    Ok(Json(json!({ "ok": true, "tunnel": state })))
}

pub async fn tunnel_stop() -> laravel::Result<Json<Value>> {
    let mut state = merge_setting("tunnel", json!({})).await?;
    if let Some(map) = state.as_object_mut() {
        map.insert("running".into(), json!(false));
        map.insert("stoppedAt".into(), json!(now_iso()));
    }
    store_setting("tunnel", state.clone()).await?;
    Ok(Json(json!({ "ok": true, "tunnel": state })))
}

/// Generic settings-backed config groups (headroom, pxpipe, plugins, mcp).
pub async fn config_show_for(group: &str) -> laravel::Result<Json<Value>> {
    if group == "mitm" {
        let status = crate::services::mitm::status().await?;
        return Ok(Json(json!({ "group": group, "value": status })));
    }
    let settings = settings::read().await?;
    Ok(Json(
        json!({ "group": group, "value": object_or_empty(&settings, group) }),
    ))
}

async fn config_update_for(group: &str, request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if group == "mitm" {
        let status = crate::services::mitm::update(&body).await?;
        return Ok(Json(json!({ "group": group, "value": status })));
    }
    let value = merge_setting(group, body).await?;
    Ok(Json(json!({ "group": group, "value": value })))
}

pub async fn config_show(Params(group): Params<String>) -> laravel::Result<Json<Value>> {
    config_show_for(&group).await
}

pub async fn config_update(Params(group): Params<String>, request: Request) -> laravel::Result<Json<Value>> {
    config_update_for(&group, request).await
}

pub async fn headroom_show() -> laravel::Result<Json<Value>> {
    config_show_for("headroom").await
}
pub async fn headroom_update(request: Request) -> laravel::Result<Json<Value>> {
    config_update_for("headroom", request).await
}
pub async fn pxpipe_show() -> laravel::Result<Json<Value>> {
    config_show_for("pxpipe").await
}
pub async fn pxpipe_update(request: Request) -> laravel::Result<Json<Value>> {
    config_update_for("pxpipe", request).await
}
pub async fn plugins_show() -> laravel::Result<Json<Value>> {
    config_show_for("plugins").await
}
pub async fn plugins_update(request: Request) -> laravel::Result<Json<Value>> {
    config_update_for("plugins", request).await
}
pub async fn mcp_show() -> laravel::Result<Json<Value>> {
    config_show_for("mcp").await
}
pub async fn mcp_update(request: Request) -> laravel::Result<Json<Value>> {
    config_update_for("mcp", request).await
}

/// `GET /api/memory` — stored memory entries.
pub async fn memory_index() -> laravel::Result<Json<Value>> {
    let entries = kv::list("memory").await?;
    Ok(Json(json!({ "memories": entries })))
}

/// `POST /api/memory` — store a memory entry.
pub async fn memory_store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = format!("mem-{}", uuid::Uuid::new_v4().simple());
    let mut record = body.clone();
    if let Some(map) = record.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.entry("createdAt").or_insert_with(|| json!(now_iso()));
    }
    kv::put("memory", &id, &record).await?;
    Ok(Response::new(Json(record)).with_status(201))
}

/// `DELETE /api/memory/{id}` — delete a memory entry.
pub async fn memory_destroy(Params(id): Params<String>) -> laravel::Result<Json<Value>> {
    kv::delete("memory", &id).await?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

/// `GET /api/translator/status` — supported client/upstream formats and registry stats.
pub async fn translator_status() -> laravel::Result<Json<Value>> {
    let entries = providers::all();
    let model_count: usize = entries.iter().map(|entry| providers::models(entry).len()).sum();
    Ok(Json(json!({
        "clientFormats": ["openai", "claude", "responses", "gemini"],
        "upstreamFormats": ["openai", "claude", "gemini"],
        "providers": entries.len(),
        "models": model_count,
    })))
}

/// `POST /api/translator/test` — round-trip a request/response through the translator.
pub async fn translator_test(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let from = body.get("from").and_then(Value::as_str).unwrap_or("openai");
    let to = body.get("to").and_then(Value::as_str).unwrap_or("claude");
    let payload = body.get("body").cloned().unwrap_or_else(|| json!({}));
    let model = body.get("model").and_then(Value::as_str).unwrap_or("gpt-4o-mini");
    let openai = match from {
        "claude" => translator::claude_request_to_openai(&payload, model),
        "responses" => translator::responses_request_to_openai(&payload, model),
        "gemini" => translator::gemini_request_to_openai(&payload, model),
        _ => payload.clone(),
    };
    let output = match to {
        "claude" => translator::openai_to_claude_request(&openai, model),
        "gemini" => translator::openai_to_gemini_request(&openai),
        "responses" => json!({
            "model": model,
            "input": openai.get("messages").cloned().unwrap_or_else(|| json!([])),
            "instructions": openai.get("system").cloned().unwrap_or(Value::Null),
        }),
        _ => openai.clone(),
    };
    Ok(Json(
        json!({ "from": from, "to": to, "openai": openai, "output": output }),
    ))
}

/// `GET /api/translator/console-logs` — snapshot of buffered console log lines.
pub async fn console_logs_index() -> Json<Value> {
    Json(json!({ "logs": crate::services::console_log::snapshot() }))
}

/// `DELETE /api/translator/console-logs` — clear console log buffer and notify SSE clients.
pub async fn console_logs_clear() -> Json<Value> {
    crate::services::console_log::clear();
    Json(json!({ "ok": true }))
}

/// `GET /api/translator/console-logs/stream` — SSE stream of live console log lines.
pub async fn console_logs_stream() -> Response {
    let streamed = laravel::http::Streamed::channel(move |sender| async move {
        let mut rx = crate::services::console_log::subscribe();
        let init = json!({
            "type": "init",
            "logs": crate::services::console_log::snapshot(),
        });
        if sender.send(format!("data: {init}\n\n")).await.is_err() {
            return Ok(());
        }
        loop {
            tokio::select! {
                event = rx.recv() => {
                    match event {
                        Ok(crate::services::console_log::ConsoleEvent::Line(line)) => {
                            let payload = json!({ "type": "line", "line": line });
                            if sender.send(format!("data: {payload}\n\n")).await.is_err() {
                                break;
                            }
                        }
                        Ok(crate::services::console_log::ConsoleEvent::Clear) => {
                            let payload = json!({ "type": "clear" });
                            if sender.send(format!("data: {payload}\n\n")).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                    if sender.send(": ping\n\n".to_string()).await.is_err() {
                        break;
                    }
                }
            }
        }
        Ok(())
    });
    Response::new(
        streamed
            .content_type("text/event-stream")
            .with_header("cache-control", "no-cache")
            .with_header("connection", "keep-alive")
            .with_header("x-accel-buffering", "no"),
    )
}

/// `GET /api/media-providers` — providers that offer media models.
pub async fn media_providers() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let mut groups: Map<String, Value> = Map::new();
    for entry in providers::all() {
        let id = providers::id_of(entry);
        let alias = providers::alias_of(entry);
        let media: Vec<Value> = providers::models(entry)
            .iter()
            .filter(|model| {
                let kind = model
                    .get("kind")
                    .or_else(|| model.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("llm");
                kind != "llm"
            })
            .cloned()
            .collect();
        if !media.is_empty() {
            groups.insert(id.to_string(), json!({ "id": id, "alias": alias, "models": media }));
        }
    }
    Ok(Json(json!({
        "providers": Value::Object(groups),
        "settings": object_or_empty(&settings, "mediaProviders"),
    })))
}

/// `POST /api/media-providers` — save media provider preferences.
pub async fn media_providers_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let value = merge_setting("mediaProviders", body).await?;
    Ok(Json(json!({ "settings": value })))
}

/// `GET /api/dashboard-jobs` — recorded dashboard jobs.
pub async fn dashboard_jobs_index() -> laravel::Result<Json<Value>> {
    let jobs = kv::list("dashboard_jobs").await?;
    Ok(Json(json!({ "jobs": jobs })))
}

/// `POST /api/dashboard-jobs` — record a dashboard job.
pub async fn dashboard_jobs_store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = format!("job-{}", uuid::Uuid::new_v4().simple());
    let mut record = body.clone();
    if let Some(map) = record.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.entry("status").or_insert_with(|| json!("queued"));
        map.entry("createdAt").or_insert_with(|| json!(now_iso()));
    }
    kv::put("dashboard_jobs", &id, &record).await?;
    Ok(Response::new(Json(record)).with_status(201))
}

/// `GET /api/queue` — database queue statistics.
pub async fn queue_status() -> laravel::Result<Json<Value>> {
    let pending = laravel::db::query!("SELECT COUNT(*) AS count FROM jobs")
        .select_one()
        .await?
        .and_then(|row| row.try_get::<Option<i64>>("count").ok().flatten())
        .unwrap_or(0);
    let failed = laravel::db::query!("SELECT COUNT(*) AS count FROM failed_jobs")
        .select_one()
        .await?
        .and_then(|row| row.try_get::<Option<i64>>("count").ok().flatten())
        .unwrap_or(0);
    Ok(Json(json!({ "pending": pending, "failed": failed })))
}
