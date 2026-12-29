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

fn default_api_base_url() -> String {
    let base = std::env::var("APP_URL")
        .ok()
        .map(|s| s.trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let port = std::env::var("PORT").unwrap_or_else(|_| "20128".to_string());
            format!("http://127.0.0.1:{port}")
        });
    format!("{base}/v1")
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
    entry.entry("baseUrl").or_insert_with(|| json!(default_api_base_url()));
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
    let default_base = default_api_base_url();
    let base_url = config.get("baseUrl").and_then(Value::as_str).unwrap_or(&default_base);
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

pub async fn cli_tool_settings_show(Params(path): Params<String>) -> laravel::Result<Response> {
    let Some(tool) = cli_tool_id(&path) else {
        return Ok(Response::new(Json(json!({ "error": "Invalid CLI tool settings route" }))).with_status(404));
    };
    let current = settings::read().await?;
    let config = current
        .get("cliTools")
        .and_then(|tools| tools.get(&tool))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut public_config = config.clone();
    let has_api_key = public_config
        .as_object_mut()
        .and_then(|config| config.remove("apiKey"))
        .and_then(|value| value.as_str().map(|key| !key.is_empty()))
        .unwrap_or(false);
    let base_url = config.get("baseUrl").and_then(Value::as_str).unwrap_or("");
    let has_9router = ["localhost", "127.0.0.1", "9router"]
        .iter()
        .any(|host| base_url.to_ascii_lowercase().contains(host));
    Ok(Response::new(Json(json!({
        "installed": false,
        "config": public_config,
        "settings": { "hasApiKey": has_api_key },
        "has9Router": has_9router,
        "authPath": "9Router settings",
        "message": "Direct CLI config-file access is not available in this Rust build; use Manual Config to apply settings."
    }))))
}

pub async fn cli_tool_settings_update(Params(path): Params<String>, request: Request) -> laravel::Result<Response> {
    let Some(tool) = cli_tool_id(&path) else {
        return Ok(Response::new(Json(json!({ "error": "Invalid CLI tool settings route" }))).with_status(404));
    };
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut current = settings::read().await?;
    let mut tools = current
        .get("cliTools")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut config = tools.get(&tool).and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(patch) = body.as_object() {
        for (key, value) in patch {
            config.insert(key.clone(), value.clone());
        }
    }
    config.insert("updatedAt".into(), json!(now_iso()));
    tools.insert(tool.clone(), Value::Object(config));
    if let Some(settings) = current.as_object_mut() {
        settings.insert("cliTools".into(), Value::Object(tools));
    }
    settings::write(&current).await?;
    Ok(Response::new(Json(json!({
        "success": true,
        "message": "Settings saved in 9Router; use Manual Config to apply them to the CLI tool.",
        "tool": tool
    }))))
}

pub async fn cli_tool_settings_delete(Params(path): Params<String>) -> laravel::Result<Response> {
    let Some(tool) = cli_tool_id(&path) else {
        return Ok(Response::new(Json(json!({ "error": "Invalid CLI tool settings route" }))).with_status(404));
    };
    let mut current = settings::read().await?;
    if let Some(tools) = current.get_mut("cliTools").and_then(Value::as_object_mut) {
        tools.remove(&tool);
    }
    settings::write(&current).await?;
    Ok(Response::new(Json(json!({
        "success": true,
        "message": "9Router CLI settings removed"
    }))))
}

fn cli_tool_id(path: &str) -> Option<String> {
    let tool = path.strip_suffix("-settings")?;
    if tool.is_empty()
        || !tool
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return None;
    }
    Some(tool.to_string())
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

const ALLOWED_CONFIG_GROUPS: &[&str] = &["headroom", "pxpipe", "mitm"];

/// Generic settings-backed config groups (allowlisted: headroom, pxpipe, mitm).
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

pub async fn config_show(Params(group): Params<String>) -> laravel::Result<Response> {
    if !ALLOWED_CONFIG_GROUPS.contains(&group.as_str()) {
        return Ok(Response::new(Json(json!({ "error": "Unknown config group" }))).with_status(404));
    }
    Ok(Response::new(config_show_for(&group).await?))
}

pub async fn config_update(Params(group): Params<String>, request: Request) -> laravel::Result<Response> {
    if !ALLOWED_CONFIG_GROUPS.contains(&group.as_str()) {
        return Ok(Response::new(Json(json!({ "error": "Unknown config group" }))).with_status(404));
    }
    Ok(Response::new(config_update_for(&group, request).await?))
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

#[laravel::query]
pub struct DashboardJobQuery {
    id: Option<String>,
}

/// `GET /api/dashboard-jobs` — list dashboard jobs, or fetch one by `?id=`.
pub async fn dashboard_jobs_index(Query(query): Query<DashboardJobQuery>) -> laravel::Result<Response> {
    if let Some(id) = query.id.filter(|s| !s.trim().is_empty()) {
        return match kv::get("dashboard_jobs", &id).await? {
            Some(job) => Ok(Response::new(Json(json!({ "job": job })))),
            None => Ok(Response::new(Json(json!({ "error": "Job not found" }))).with_status(404)),
        };
    }
    let mut jobs = kv::list("dashboard_jobs").await?;
    jobs.sort_by(|left, right| {
        right
            .get("createdAt")
            .and_then(Value::as_str)
            .cmp(&left.get("createdAt").and_then(Value::as_str))
    });
    jobs.truncate(20);
    Ok(Response::new(Json(json!({ "jobs": jobs, "pollMs": 1000 }))))
}

/// `POST /api/dashboard-jobs` — start a background dashboard job (secrets in `payload` are never persisted).
pub async fn dashboard_jobs_store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = format!("job-{}", uuid::Uuid::new_v4().simple());
    let kind = body
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| kind.clone());
    let payload = body.get("payload").cloned().unwrap_or_else(|| json!({}));
    let created_at = now_iso();

    let mut record = if kind.is_empty() {
        body.clone()
    } else {
        json!({
            "kind": kind,
            "title": title,
            "progress": 0,
            "message": "Starting",
            "result": Value::Null,
            "error": Value::Null,
            "cancelRequested": false,
            "pollMs": 1000,
        })
    };
    if let Some(map) = record.as_object_mut() {
        map.remove("payload");
        map.insert("id".into(), json!(id));
        map.insert("jobId".into(), json!(id));
        map.entry("status").or_insert_with(|| json!("queued"));
        map.entry("createdAt").or_insert_with(|| json!(created_at));
        map.entry("updatedAt").or_insert_with(|| json!(created_at));
    }
    kv::put("dashboard_jobs", &id, &record).await?;

    if matches!(
        kind.as_str(),
        "deploy-relay" | "redeploy-relay" | "redeploy-outdated" | "health-check"
    ) {
        let job_id = id.clone();
        let kind_bg = kind.clone();
        let _ = laravel::task::background(async move {
            run_dashboard_job(job_id, kind_bg, payload).await;
            Ok(())
        });
    }

    Ok(Response::new(Json(record)).with_status(201))
}

async fn update_dashboard_job(id: &str, patch: Value) -> Option<Value> {
    let mut current = kv::get("dashboard_jobs", id).await.ok().flatten()?;
    if let (Some(target), Some(source)) = (current.as_object_mut(), patch.as_object()) {
        for (k, v) in source {
            target.insert(k.clone(), v.clone());
        }
        target.insert("updatedAt".into(), json!(now_iso()));
    }
    let _ = kv::put("dashboard_jobs", id, &current).await;
    Some(current)
}

async fn run_dashboard_job(id: String, kind: String, payload: Value) {
    update_dashboard_job(
        &id,
        json!({ "status": "running", "progress": 10, "message": "Running" }),
    )
    .await;

    match kind.as_str() {
        "deploy-relay" => {
            let provider = payload.get("provider").and_then(Value::as_str).unwrap_or("").trim();
            let provider_label = match provider {
                "vercel" => "Vercel",
                "cloudflare" => "Cloudflare Worker",
                "netlify" => "Netlify",
                other => other,
            };
            update_dashboard_job(
                &id,
                json!({
                    "progress": 20,
                    "message": format!("Deploying {provider_label} relay..."),
                }),
            )
            .await;
            let form = payload.get("form").cloned().unwrap_or_else(|| json!({}));
            let res = match provider {
                "vercel" => {
                    let token = form.get("vercelToken").and_then(Value::as_str).unwrap_or("");
                    let name = form.get("projectName").and_then(Value::as_str);
                    let transport = form.get("transport").and_then(Value::as_str);
                    crate::services::relay_deploy::deploy_vercel(token, name, transport, None, None).await
                }
                "cloudflare" => {
                    let account_id = form.get("accountId").and_then(Value::as_str).unwrap_or("");
                    let token = form.get("apiToken").and_then(Value::as_str).unwrap_or("");
                    let name = form.get("projectName").and_then(Value::as_str);
                    crate::services::relay_deploy::deploy_cloudflare(account_id, token, name, None, None).await
                }
                "netlify" => {
                    let token = form.get("netlifyToken").and_then(Value::as_str).unwrap_or("");
                    let name = form
                        .get("projectName")
                        .or_else(|| form.get("siteName"))
                        .and_then(Value::as_str);
                    crate::services::relay_deploy::deploy_netlify(token, name, None, None, None).await
                }
                _ => Err(crate::services::relay_deploy::DeployError::new(
                    400,
                    "Unknown relay provider",
                )),
            };
            match res {
                Ok(deployed) => {
                    let redacted = crate::http::handlers::proxy_pools::redact_pool(deployed.proxy_pool);
                    update_dashboard_job(
                        &id,
                        json!({
                            "status": "done",
                            "progress": 100,
                            "message": format!("Deployed: {}", deployed.deploy_url),
                            "result": { "deployUrl": deployed.deploy_url, "proxyPool": redacted },
                        }),
                    )
                    .await;
                }
                Err(err) => {
                    update_dashboard_job(
                        &id,
                        json!({
                            "status": "error",
                            "progress": 100,
                            "message": err.message,
                            "error": err.message,
                        }),
                    )
                    .await;
                }
            }
        }
        "redeploy-relay" => {
            let pool_id = payload.get("poolId").and_then(Value::as_str).unwrap_or("").trim();
            let pool_name = crate::services::storage::proxy_pools::get(pool_id)
                .await
                .ok()
                .flatten()
                .and_then(|p| p.get("name").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| pool_id.to_string());
            update_dashboard_job(
                &id,
                json!({
                    "progress": 25,
                    "message": format!("Redeploying {pool_name}..."),
                }),
            )
            .await;
            let overrides = payload.get("overrides");
            match crate::services::relay_deploy::redeploy_pool(pool_id, overrides).await {
                Ok(deployed) => {
                    let redacted = crate::http::handlers::proxy_pools::redact_pool(deployed.proxy_pool);
                    update_dashboard_job(
                        &id,
                        json!({
                            "status": "done",
                            "progress": 100,
                            "message": format!("Redeployed: {}", deployed.deploy_url),
                            "result": { "deployUrl": deployed.deploy_url, "proxyPool": redacted },
                        }),
                    )
                    .await;
                }
                Err(err) => {
                    update_dashboard_job(
                        &id,
                        json!({
                            "status": "error",
                            "progress": 100,
                            "message": err.message,
                            "error": err.message,
                        }),
                    )
                    .await;
                }
            }
        }
        "redeploy-outdated" => {
            update_dashboard_job(
                &id,
                json!({
                    "progress": 20,
                    "message": "Redeploying outdated relays...",
                }),
            )
            .await;
            let summary = crate::services::relay_deploy::redeploy_outdated_pools().await;
            let attempted = summary.get("attempted").and_then(Value::as_u64).unwrap_or(0);
            let succeeded = summary.get("succeeded").and_then(Value::as_u64).unwrap_or(0);
            let failed = summary.get("failed").and_then(Value::as_u64).unwrap_or(0);
            let msg = if attempted == 0 {
                "All relays are up to date".to_string()
            } else {
                format!("Redeployed {succeeded}/{attempted} relays ({failed} failed)")
            };
            update_dashboard_job(
                &id,
                json!({
                    "status": "done",
                    "progress": 100,
                    "message": msg,
                    "result": summary,
                }),
            )
            .await;
        }
        "health-check" => {
            let pool_ids: Vec<String> = payload
                .get("poolIds")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            let total = pool_ids.len();
            if total == 0 {
                update_dashboard_job(
                    &id,
                    json!({
                        "status": "done",
                        "progress": 100,
                        "message": "Nothing to test",
                        "result": { "alive": 0, "dead": 0, "deadIds": [], "total": 0 },
                    }),
                )
                .await;
                return;
            }
            let target = std::env::var("PROXY_TEST_URL")
                .ok()
                .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                .unwrap_or_else(|| "https://google.com/".to_string());
            let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
            let alive = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let done = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let dead_ids = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));

            let tasks = pool_ids.into_iter().map(|pid| {
                let id = id.clone();
                let target = target.clone();
                let sem = sem.clone();
                let alive = alive.clone();
                let done = done.clone();
                let dead_ids = dead_ids.clone();
                async move {
                    let Ok(_permit) = sem.acquire_owned().await else {
                        return;
                    };
                    if let Some(current) = kv::get("dashboard_jobs", &id).await.ok().flatten()
                        && (current.get("cancelRequested").and_then(Value::as_bool) == Some(true)
                            || current.get("status").and_then(Value::as_str) == Some("cancelled"))
                    {
                        return;
                    }
                    let ok = if let Ok(Some(pool)) = crate::services::storage::proxy_pools::get(&pid).await {
                        if crate::services::gateway::proxy::is_combo_pool(&pool) {
                            let member_ids = crate::services::gateway::proxy::combo_pool_ids(&pool);
                            let all_pools = crate::services::storage::proxy_pools::list().await.unwrap_or_default();
                            let any_active = member_ids.iter().any(|mid| {
                                all_pools.iter().any(|p| {
                                    p.get("id").and_then(Value::as_str) == Some(mid.as_str())
                                        && !crate::services::gateway::proxy::is_combo_pool(p)
                                        && p.get("isActive").and_then(Value::as_bool) != Some(false)
                                })
                            });
                            let patch = json!({
                                "testStatus": if any_active { "active" } else { "error" },
                                "lastTestedAt": now_iso(),
                                "lastError": if any_active { Value::Null } else { json!("No active member pools") },
                            });
                            let _ = crate::services::storage::proxy_pools::update(&pid, &patch).await;
                            any_active
                        } else if let Some(url) = crate::services::gateway::proxy::pool_proxy_url(&pool) {
                            let outcome =
                                crate::services::gateway::proxy::probe_relay_pool(&pool, &url, &target, None, None)
                                    .await;
                            let patch = json!({
                                "testStatus": if outcome.ok { "active" } else { "error" },
                                "lastTestedAt": now_iso(),
                                "lastError": if outcome.ok { Value::Null } else { json!(outcome.error.clone().unwrap_or_else(|| "Proxy test failed".to_string())) },
                                "egressIp": outcome.egress_ip,
                                "egressChanged": outcome.egress_changed,
                                "lastLatencyMs": outcome.elapsed_ms,
                                "latencyMs": outcome.elapsed_ms,
                                "isActive": outcome.ok,
                            });
                            if outcome.ok {
                                crate::services::gateway::proxy::record_proxy_latency(&pid, outcome.elapsed_ms);
                            }
                            let _ = crate::services::storage::proxy_pools::update(&pid, &patch).await;
                            outcome.ok
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if ok {
                        alive.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    } else {
                        dead_ids.lock().await.push(pid);
                    }
                    let finished = done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let progress = (finished * 100 / total) as u64;
                    update_dashboard_job(
                        &id,
                        json!({
                            "progress": progress,
                            "message": format!("{finished}/{total} proxies tested"),
                        }),
                    )
                    .await;
                }
            });
            futures::future::join_all(tasks).await;

            let alive_count = alive.load(std::sync::atomic::Ordering::SeqCst);
            let done_count = done.load(std::sync::atomic::Ordering::SeqCst);
            let dead_list = dead_ids.lock().await.clone();
            let cancelled = kv::get("dashboard_jobs", &id).await.ok().flatten().is_some_and(|c| {
                c.get("cancelRequested").and_then(Value::as_bool) == Some(true)
                    || c.get("status").and_then(Value::as_str) == Some("cancelled")
            });
            if cancelled {
                update_dashboard_job(
                    &id,
                    json!({
                        "status": "cancelled",
                        "message": format!("Stopped after {done_count}/{total}"),
                        "result": { "alive": alive_count, "dead": dead_list.len(), "deadIds": dead_list, "total": total },
                    }),
                )
                .await;
            } else {
                update_dashboard_job(
                    &id,
                    json!({
                        "status": "done",
                        "progress": 100,
                        "message": format!("Alive: {alive_count}, Dead: {}", dead_list.len()),
                        "result": { "alive": alive_count, "dead": dead_list.len(), "deadIds": dead_list, "total": total },
                    }),
                )
                .await;
            }
        }
        _ => {}
    }
}

#[laravel::query]
pub struct DashboardJobDeleteQuery {
    id: Option<String>,
}

/// `DELETE /api/dashboard-jobs` — cancel a running job or delete a finished job by `?id=` or JSON `{ id }`.
pub async fn dashboard_jobs_destroy(
    Query(query): Query<DashboardJobDeleteQuery>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = query
        .id
        .or_else(|| body.get("id").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    if !id.is_empty() {
        if let Some(current) = kv::get("dashboard_jobs", &id).await?
            && matches!(
                current.get("status").and_then(Value::as_str),
                Some("queued" | "running")
            )
        {
            update_dashboard_job(
                &id,
                json!({
                    "status": "cancelled",
                    "cancelRequested": true,
                    "message": "Cancelled",
                }),
            )
            .await;
        } else {
            let _ = kv::delete("dashboard_jobs", &id).await;
        }
    }
    Ok(Json(json!({ "ok": true })))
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

/// `GET /api/audit-log` — dashboard mutation events list (`?limit=1..500&action=...`).
pub async fn audit_log(request: Request) -> laravel::Result<Json<Value>> {
    let query = request.uri().query().unwrap_or("");
    let mut limit = 100i64;
    let mut action_filter: Option<String> = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "limit" => {
                    if let Ok(parsed) = v.parse::<i64>() {
                        limit = parsed;
                    }
                }
                "action" if !v.is_empty() => {
                    action_filter = Some(v.to_string());
                }
                _ => {}
            }
        }
    }
    let limit = limit.clamp(1, 500);
    let entries = crate::services::storage::observability::list_audit_events(limit, action_filter.as_deref()).await?;
    Ok(Json(json!({ "entries": entries })))
}

/// `GET /api/cli-tools/all-statuses` — status map for all CLI tools.
pub async fn cli_tools_all_statuses() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let stored = settings
        .get("cliTools")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut map: Map<String, Value> = Map::new();
    for (id, mut val) in stored {
        if let Some(map) = val.as_object_mut() {
            map.remove("apiKey");
        }
        let configured = val
            .get("baseUrl")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        map.insert(
            id,
            json!({ "installed": false, "configured": configured, "config": val }),
        );
    }
    Ok(Json(Value::Object(map)))
}

/// `GET /api/cli-tools/provider-catalogue` — built-in provider catalog for CLI tool setup.
pub async fn cli_tools_provider_catalogue() -> Json<Value> {
    let items: Vec<Value> = providers::all()
        .iter()
        .map(|entry| {
            json!({
                "id": providers::id_of(entry),
                "alias": providers::alias_of(entry),
                "baseUrl": providers::base_url(entry),
                "models": providers::models(entry).len(),
            })
        })
        .collect();
    Json(json!({ "providers": items }))
}

/// `GET /api/token-saver/cache-stats` — prompt-cache savings summary.
pub async fn token_saver_cache_stats() -> laravel::Result<Json<Value>> {
    let entries = crate::services::storage::usage::recent(1000).await?;
    let cached = entries
        .iter()
        .filter(|e| e.get("cached").and_then(Value::as_bool).unwrap_or(false))
        .count();
    Ok(Json(
        json!({ "hits": cached, "misses": entries.len().saturating_sub(cached), "savedTokens": 0 }),
    ))
}

/// `GET /api/headroom/status` and `/extras` — headroom proxy status.
pub async fn headroom_status() -> Json<Value> {
    Json(json!({ "running": false, "installed": false, "enabled": false }))
}

/// `POST /api/headroom/{start,stop,restart}` — headroom lifecycle ack.
pub async fn headroom_action() -> Json<Value> {
    Json(json!({ "ok": true, "running": false }))
}

/// `GET /api/pxpipe/{status,health,stats,logs}` — pxpipe status.
pub async fn pxpipe_status() -> Json<Value> {
    Json(json!({ "running": false, "installed": false, "healthy": false, "logs": [] }))
}

/// `POST /api/pxpipe/{action}` — pxpipe lifecycle ack.
pub async fn pxpipe_action(Params(action): Params<String>) -> Json<Value> {
    Json(json!({ "ok": true, "action": action, "running": false }))
}

/// `POST /api/translator/translate` and `/send` — translate payload.
pub async fn translator_translate(request: Request) -> laravel::Result<Json<Value>> {
    translator_test(request).await
}

#[laravel::query]
pub struct TtsVoicesQuery {
    provider: Option<String>,
    lang: Option<String>,
}

/// `GET /api/media-providers/tts/voices` — TTS voice list grouped by language.
pub async fn tts_voices(Query(query): Query<TtsVoicesQuery>) -> Json<Value> {
    let provider = query.provider.as_deref().unwrap_or("edge-tts");
    Json(crate::services::gateway::media::list_tts_voices(provider, query.lang.as_deref()).await)
}

pub async fn tts_elevenlabs_voices(Query(query): Query<TtsVoicesQuery>) -> Json<Value> {
    Json(crate::services::gateway::media::list_elevenlabs_voices(query.lang.as_deref()).await)
}

pub async fn tts_elevenlabs_models() -> Json<Value> {
    Json(crate::services::gateway::media::list_elevenlabs_models().await)
}

pub async fn tts_deepgram_voices(Query(query): Query<TtsVoicesQuery>) -> Json<Value> {
    Json(crate::services::gateway::media::list_deepgram_voices(query.lang.as_deref()).await)
}

pub async fn tts_inworld_voices(Query(query): Query<TtsVoicesQuery>) -> Json<Value> {
    Json(crate::services::gateway::media::list_inworld_voices(query.lang.as_deref()).await)
}

pub async fn tts_minimax_voices(Query(query): Query<TtsVoicesQuery>) -> Json<Value> {
    let provider = query.provider.as_deref().unwrap_or("minimax");
    Json(crate::services::gateway::media::list_minimax_voices(provider, query.lang.as_deref()).await)
}

/// `GET /api/tunnel/tailscale-check` — tailscale availability.
pub async fn tunnel_tailscale_check() -> Json<Value> {
    Json(json!({ "installed": false, "connected": false }))
}

/// `POST /api/providers/test-batch` — probe active connections filtered by `{ mode, providerId }`.
pub async fn providers_test_batch(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or("all");
    let provider_id = body.get("providerId").and_then(Value::as_str).filter(|s| !s.is_empty());

    let list = crate::services::storage::providers::list().await?;
    let targets: Vec<Value> = list
        .into_iter()
        .filter(|conn| {
            if !conn.get("isActive").and_then(Value::as_bool).unwrap_or(true) {
                return false;
            }
            if let Some(pid) = provider_id {
                return conn.get("provider").and_then(Value::as_str) == Some(pid);
            }
            let auth_type = conn.get("authType").and_then(Value::as_str).unwrap_or("apikey");
            let is_no_auth = conn
                .get("provider")
                .and_then(Value::as_str)
                .and_then(crate::services::gateway::providers::find)
                .is_some_and(crate::services::gateway::providers::no_auth);
            match mode {
                "oauth" => auth_type == "oauth",
                "free" => is_no_auth || auth_type == "free",
                "apikey" => auth_type != "oauth" && !is_no_auth && auth_type != "free",
                _ => true,
            }
        })
        .collect();

    let mut results = Vec::with_capacity(targets.len());
    let mut passed = 0usize;
    let mut failed = 0usize;
    for conn in &targets {
        let res = crate::services::gateway::chat::probe_connection(conn, None).await;
        if res.get("valid").and_then(Value::as_bool).unwrap_or(false) {
            passed += 1;
        } else {
            failed += 1;
        }
        results.push(res);
    }

    Ok(Json(json!({
        "ok": true,
        "mode": mode,
        "tested": results.len(),
        "summary": {
            "total": results.len(),
            "passed": passed,
            "failed": failed,
        },
        "results": results,
    })))
}

/// `POST /api/tunnel/tailscale-install` — server builds do not auto-install OS packages.
pub async fn tunnel_tailscale_install() -> Response {
    let payload = json!({
        "error": "Automatic Tailscale installation from the dashboard is disabled on server builds. Install Tailscale on the host (e.g. curl -fsSL https://tailscale.com/install.sh | sh) and refresh.",
    });
    let body = format!("event: error\ndata: {payload}\n\n");
    Response::new(body)
        .with_header("content-type", "text/event-stream")
        .with_header("cache-control", "no-cache")
}
