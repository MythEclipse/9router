use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL;
use laravel::http::{Request, Response, UploadedFile};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};

use crate::services::gateway::{account_rotation, chat, oauth_refresh, opencode, providers, proxy};
use crate::services::storage::{api_keys, combos, kv, now_iso, provider_nodes, providers as provider_store, settings};

// ── Target & connection resolution ──────────────────────────────────────────

#[derive(Clone)]
pub(crate) struct MediaTarget {
    pub provider_id: String,
    pub provider_alias: String,
    pub provider_entry: Option<&'static Value>,
    pub model_id: String,
    pub upstream_model: String,
    #[allow(dead_code)]
    pub is_combo: bool,
    pub node_base_url: Option<String>,
    pub node_headers: Option<Value>,
}

fn is_no_auth_entry(entry: Option<&Value>, config_key: &str) -> bool {
    let Some(entry) = entry else { return false };
    if entry.get("noAuth").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if providers::no_auth(entry) {
        return true;
    }
    entry
        .get(config_key)
        .and_then(|c| c.get("authType"))
        .and_then(Value::as_str)
        == Some("none")
}

fn split_model_ref(raw: &str) -> (&str, &str) {
    let trimmed = raw.trim();
    match trimmed.split_once('/') {
        Some((alias, rest)) => (alias.trim(), rest.trim()),
        None => (trimmed, ""),
    }
}

fn connection_base_url(conn: Option<&Value>) -> Option<String> {
    let conn = conn?;
    conn.get("baseUrl")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            conn.get("providerSpecificData")
                .and_then(|d| d.get("baseUrl"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .map(|s| s.trim().trim_end_matches('/').to_string())
}

fn is_round_robin_combo(settings_val: &Value, combo_name: &str) -> bool {
    settings_val
        .get("comboStrategies")
        .and_then(|s| s.get(combo_name))
        .and_then(|c| c.get("fallbackStrategy"))
        .and_then(Value::as_str)
        == Some("round-robin")
}

pub(crate) async fn resolve_media_targets(model_str: &str) -> Vec<MediaTarget> {
    let model = model_str.trim().strip_suffix("[1m]").unwrap_or(model_str.trim());
    if model.is_empty() {
        return Vec::new();
    }

    let settings_val = settings::read().await.unwrap_or_else(|_| json!({}));

    if let Ok(Some(combo)) = combos::find_by_name(model).await {
        let mut targets = Vec::new();
        if let Some(list) = combo.get("models").and_then(Value::as_array) {
            for item in list {
                let member = item
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| item.get("model").and_then(Value::as_str).map(str::to_string))
                    .or_else(|| item.get("id").and_then(Value::as_str).map(str::to_string));
                if let Some(member) = member {
                    let mut resolved = resolve_single_target(&member).await;
                    for t in &mut resolved {
                        t.is_combo = true;
                    }
                    targets.append(&mut resolved);
                }
            }
        }
        if !targets.is_empty() {
            if is_round_robin_combo(&settings_val, model) {
                let idx = (chrono::Utc::now().timestamp_millis() as usize) % targets.len();
                targets.rotate_left(idx);
            }
            return targets;
        }
    }

    if let Some(mapped) = settings_val
        .get("modelAliases")
        .and_then(|a| a.get(model))
        .and_then(Value::as_str)
    {
        let resolved = resolve_single_target(mapped).await;
        if !resolved.is_empty() {
            return resolved;
        }
    }

    resolve_single_target(model).await
}

async fn resolve_single_target(model: &str) -> Vec<MediaTarget> {
    let (alias, rest) = split_model_ref(model);

    if let Some(entry) = providers::find(alias) {
        let upstream = if rest.is_empty() {
            String::new()
        } else {
            providers::upstream_model_id(entry, rest)
        };
        return vec![MediaTarget {
            provider_id: providers::id_of(entry).to_string(),
            provider_alias: providers::alias_of(entry).to_string(),
            provider_entry: Some(entry),
            model_id: rest.to_string(),
            upstream_model: upstream,
            is_combo: false,
            node_base_url: None,
            node_headers: None,
        }];
    }

    if let Ok(nodes) = provider_nodes::list().await
        && let Some(node) = nodes.into_iter().find(|n| {
            n.get("prefix").and_then(Value::as_str) == Some(alias) || n.get("id").and_then(Value::as_str) == Some(alias)
        })
    {
        let node_id = node.get("id").and_then(Value::as_str).unwrap_or(alias).to_string();
        return vec![MediaTarget {
            provider_id: node_id,
            provider_alias: alias.to_string(),
            provider_entry: None,
            model_id: rest.to_string(),
            upstream_model: rest.to_string(),
            is_combo: false,
            node_base_url: node.get("baseUrl").and_then(Value::as_str).map(str::to_string),
            node_headers: node.get("customHeaders").cloned(),
        }];
    }

    if !rest.is_empty() {
        return vec![MediaTarget {
            provider_id: alias.to_string(),
            provider_alias: alias.to_string(),
            provider_entry: None,
            model_id: rest.to_string(),
            upstream_model: rest.to_string(),
            is_combo: false,
            node_base_url: None,
            node_headers: None,
        }];
    }

    // Bare model id: look up registry provider listing it.
    for entry in providers::all() {
        if providers::models(entry)
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(model))
        {
            return vec![MediaTarget {
                provider_id: providers::id_of(entry).to_string(),
                provider_alias: providers::alias_of(entry).to_string(),
                provider_entry: Some(entry),
                model_id: model.to_string(),
                upstream_model: providers::upstream_model_id(entry, model),
                is_combo: false,
                node_base_url: None,
                node_headers: None,
            }];
        }
    }

    Vec::new()
}

struct ResolvedConn {
    connection: Option<Value>,
    secret: Option<String>,
    proxy_url: Option<String>,
}

async fn resolve_connections(target: &MediaTarget, pinned_id: Option<&str>, config_key: &str) -> Vec<ResolvedConn> {
    let mut conns = account_rotation::select_ordered_connections(
        &target.provider_alias,
        &target.provider_id,
        if target.model_id.is_empty() {
            None
        } else {
            Some(&target.model_id)
        },
    )
    .await
    .connections;

    if let Some(pin) = pinned_id
        && let Ok(Some(pinned)) = provider_store::get(pin).await
    {
        conns.retain(|c| c.get("id").and_then(Value::as_str) != Some(pin));
        conns.insert(0, pinned);
    }

    let mut out = Vec::new();
    for mut conn in conns {
        let conn_base = connection_base_url(Some(&conn));
        let p = proxy::resolve_proxy_for_request(
            &target.provider_id,
            Some(&conn),
            target.node_base_url.as_deref().or(conn_base.as_deref()).or_else(|| {
                target
                    .provider_entry
                    .and_then(|e| providers::media_config(e, config_key))
                    .and_then(|c| c.get("baseUrl"))
                    .and_then(Value::as_str)
            }),
            &[],
        )
        .await;
        let proxy_url = p.map(|r| r.url);
        if let Some(refreshed) = oauth_refresh::refresh_if_needed(
            &target.provider_id,
            target.provider_entry,
            &conn,
            false,
            proxy_url.as_deref(),
        )
        .await
        {
            conn = refreshed;
        }
        let secret = chat::connection_secret_of(&conn).or_else(|| chat::env_key_for(&target.provider_id));
        out.push(ResolvedConn {
            connection: Some(conn),
            secret,
            proxy_url,
        });
    }

    if out.is_empty() {
        let env_secret = chat::env_key_for(&target.provider_id);
        let no_auth = is_no_auth_entry(target.provider_entry, config_key);
        if env_secret.is_some()
            || no_auth
            || target.provider_id == "jina-reader"
            || target.provider_id == "ollama-local"
        {
            out.push(ResolvedConn {
                connection: None,
                secret: env_secret,
                proxy_url: None,
            });
        }
    }

    out
}

fn apply_auth_header(headers: &mut HeaderMap, auth_header: Option<&str>, secret: Option<&str>) {
    let Some(secret) = secret.filter(|s| !s.is_empty()) else {
        return;
    };
    let (name, value) = match auth_header.unwrap_or("bearer") {
        "none" => return,
        "x-api-key" => ("x-api-key", secret.to_string()),
        "xi-api-key" => ("xi-api-key", secret.to_string()),
        "x-subscription-token" => ("x-subscription-token", secret.to_string()),
        "x-goog-api-key" | "key" => ("x-goog-api-key", secret.to_string()),
        "token" => ("authorization", format!("Token {secret}")),
        "basic" => ("authorization", format!("Basic {secret}")),
        "authorization" => ("authorization", secret.to_string()),
        _ => ("authorization", format!("Bearer {secret}")),
    };
    if let (Ok(hn), Ok(hv)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(&value)) {
        headers.insert(hn, hv);
    }
}

fn apply_json_headers(headers: &mut HeaderMap, map_val: Option<&Value>) {
    if let Some(map) = map_val.and_then(Value::as_object) {
        for (k, v) in map {
            if let (Some(text), Ok(hn)) = (v.as_str(), HeaderName::from_bytes(k.as_bytes()))
                && let Ok(hv) = HeaderValue::from_str(text)
            {
                headers.insert(hn, hv);
            }
        }
    }
}

fn http_client(proxy_url: Option<&str>, timeout_secs: u64) -> reqwest::Client {
    if proxy_url.is_some()
        && let Ok(c) = proxy::build_http_client(proxy_url, Some(Duration::from_secs(timeout_secs)))
    {
        return c;
    }
    proxy::build_http_client(None, Some(Duration::from_secs(timeout_secs)))
        .unwrap_or_else(|_| (*chat::shared_http_client()).clone())
}

fn query_param(request: &Request, key: &str) -> Option<String> {
    let q = request.uri().query()?;
    url::form_urlencoded::parse(q.as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn authorize_and_check_model(request: &Request, model: &str) -> Result<Option<Value>, Response> {
    let key_record = chat::authorize_request(request).await?;
    if let Some(ref record) = key_record {
        if !chat::model_allowed_for_key(record, model) {
            return Err(chat::error_json(403, "Model is not allowed for this API key."));
        }
        if let Some(key_id) = record.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
            let _ = api_keys::add_usage(key_id, 0, 1).await;
        }
    }
    Ok(key_record)
}

fn join_endpoint(base: &str, suffix: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with(suffix) {
        trimmed.to_string()
    } else if trimmed.ends_with("/chat/completions") {
        let prefix = trimmed.strip_suffix("/chat/completions").unwrap_or(trimmed);
        format!("{prefix}{suffix}")
    } else if trimmed.ends_with("/v1") || trimmed.contains("/v1/") {
        format!("{trimmed}{suffix}")
    } else {
        format!("{trimmed}/v1{suffix}")
    }
}

fn extract_upstream_err(raw: &str, status: u16) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(raw)
        && let Some(msg) = parsed
            .pointer("/error/message")
            .or_else(|| parsed.get("message"))
            .or_else(|| parsed.get("error").filter(|v| v.is_string()))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    {
        return msg.trim().chars().take(300).collect();
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        format!("Upstream returned HTTP {status}")
    } else {
        trimmed.chars().take(300).collect()
    }
}

// ── Feature 1: Embeddings ───────────────────────────────────────────────────

pub async fn embeddings(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(chat::error_json(400, "Missing required field: model"));
    };
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    if body.get("input").is_none() || body.get("input").is_some_and(Value::is_null) {
        return Ok(chat::error_json(400, "Missing required field: input"));
    }
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_embeddings(&model_str, &body, pinned.as_deref()).await)
}

async fn dispatch_embeddings(model_str: &str, body: &Value, pinned: Option<&str>) -> Response {
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }

    let input = body.get("input").cloned().unwrap_or(json!(""));
    let mut last_error = String::from("All embedding attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let conns = resolve_connections(target, pinned, "embeddingConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "embeddingConfig"));

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let client = http_client(rc.proxy_url.as_deref(), 30);

            if target.provider_id == "selfhosted-embedding" && conn_base.is_none() {
                last_error =
                    "Self-hosted Embedding needs baseUrl set on the connection (e.g. http://host:8080/v1)".into();
                last_status = 400;
                continue;
            }

            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            apply_json_headers(&mut headers, target.node_headers.as_ref());
            if let Some(c) = cfg {
                apply_json_headers(&mut headers, c.get("headers"));
            }

            let (url, payload) = if target.provider_id == "gemini" {
                let raw_base = conn_base
                    .as_deref()
                    .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                    .unwrap_or("https://generativelanguage.googleapis.com/v1beta/models");
                let base = raw_base.trim_end_matches('/').trim_end_matches("/models");
                let model_path = if target.upstream_model.starts_with("models/") {
                    target.upstream_model.clone()
                } else {
                    format!("models/{}", target.upstream_model)
                };
                let is_batch = input.is_array();
                let op = if is_batch { "batchEmbedContents" } else { "embedContent" };
                let u = format!("{base}/{model_path}:{op}");
                apply_auth_header(&mut headers, Some("x-goog-api-key"), rc.secret.as_deref());
                let dim = body.get("dimensions").and_then(Value::as_u64).filter(|&d| d > 0);
                let p = if let Some(arr) = input.as_array() {
                    let reqs: Vec<Value> = arr
                        .iter()
                        .map(|item| {
                            let mut r = json!({
                                "model": model_path,
                                "content": { "parts": [{ "text": item.as_str().unwrap_or(&item.to_string()) }] }
                            });
                            if let Some(d) = dim {
                                r["outputDimensionality"] = json!(d);
                            }
                            r
                        })
                        .collect();
                    json!({ "requests": reqs })
                } else {
                    let mut r = json!({
                        "model": model_path,
                        "content": { "parts": [{ "text": input.as_str().unwrap_or(&input.to_string()) }] }
                    });
                    if let Some(d) = dim {
                        r["outputDimensionality"] = json!(d);
                    }
                    r
                };
                (u, p)
            } else if target.provider_id == "ollama-local" {
                let host = conn_base
                    .as_deref()
                    .unwrap_or("http://localhost:11434")
                    .trim_end_matches('/')
                    .trim_end_matches("/v1/embeddings")
                    .trim_end_matches("/v1");
                apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                let mut p = json!({ "model": target.upstream_model, "input": input });
                if let Some(d) = body.get("dimensions").and_then(Value::as_u64).filter(|&d| d > 0) {
                    p["dimensions"] = json!(d);
                }
                if let Some(ef) = body.get("encoding_format").and_then(Value::as_str) {
                    p["encoding_format"] = json!(ef);
                }
                (format!("{host}/v1/embeddings"), p)
            } else {
                let u = if let Some(ref b) = conn_base {
                    join_endpoint(b, "/embeddings")
                } else if let Some(cfg_url) = cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str) {
                    cfg_url.to_string()
                } else {
                    "https://api.openai.com/v1/embeddings".to_string()
                };
                if target.provider_id == "github" {
                    headers.insert("copilot-integration-id", HeaderValue::from_static("vscode-chat"));
                    headers.insert("editor-version", HeaderValue::from_static("vscode/1.99.0"));
                    headers.insert("editor-plugin-version", HeaderValue::from_static("copilot-chat/0.25.0"));
                    headers.insert("x-github-api-version", HeaderValue::from_static("2025-04-01"));
                }
                let auth_hdr = cfg.and_then(|c| c.get("authHeader")).and_then(Value::as_str);
                apply_auth_header(&mut headers, auth_hdr, rc.secret.as_deref());

                let mut p = json!({ "model": target.upstream_model, "input": input });
                if let Some(d) = body.get("dimensions").and_then(Value::as_u64).filter(|&d| d > 0) {
                    p["dimensions"] = json!(d);
                }
                if let Some(ef) = body.get("encoding_format").and_then(Value::as_str) {
                    p["encoding_format"] = json!(ef);
                }
                let input_type = body
                    .get("input_type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        target
                            .provider_entry
                            .and_then(|e| providers::find_model(e, &target.model_id))
                            .and_then(|m| m.get("inputType"))
                            .and_then(Value::as_str)
                    });
                if let Some(it) = input_type {
                    p["input_type"] = json!(it);
                }
                (u, p)
            };

            match client.post(&url).headers(headers).json(&payload).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                    let normalized = normalize_embedding_response(data, &target.model_id);
                    return Response::new(Json(normalized));
                }
                Ok(resp) => {
                    last_status = resp.status().as_u16();
                    let raw = resp.text().await.unwrap_or_default();
                    last_error = extract_upstream_err(&raw, last_status);
                }
                Err(err) => {
                    last_status = 502;
                    last_error = format!("Embedding request failed: {err}");
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

fn normalize_embedding_response(data: Value, model: &str) -> Value {
    if data.get("object").and_then(Value::as_str) == Some("list") && data.get("data").is_some_and(Value::is_array) {
        return data;
    }
    let items: Vec<Value> = if let Some(arr) = data.get("embeddings").and_then(Value::as_array) {
        arr.iter()
            .enumerate()
            .map(|(idx, emb)| {
                json!({
                    "object": "embedding",
                    "index": idx,
                    "embedding": emb.get("values").cloned().unwrap_or_else(|| json!([])),
                })
            })
            .collect()
    } else if let Some(vals) = data.pointer("/embedding/values").cloned() {
        vec![json!({
            "object": "embedding",
            "index": 0,
            "embedding": vals,
        })]
    } else {
        return data;
    };
    json!({
        "object": "list",
        "data": items,
        "model": model,
        "usage": { "prompt_tokens": 0, "total_tokens": 0 },
    })
}

// ── Feature 2: Images ───────────────────────────────────────────────────────

pub async fn images(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(chat::error_json(400, "Missing required field: model"));
    };
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    let want_binary = query_param(&request, "response_format").as_deref() == Some("binary");
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_images(&model_str, &body, want_binary, pinned.as_deref()).await)
}

async fn dispatch_images(model_str: &str, body: &Value, want_binary: bool, pinned: Option<&str>) -> Response {
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }

    let prompt = body.get("prompt").and_then(Value::as_str).unwrap_or("");
    let mut last_error = String::from("All image generation attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let conns = resolve_connections(target, pinned, "imageConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "imageConfig"));

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let client = http_client(rc.proxy_url.as_deref(), 90);
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            if let Some(c) = cfg {
                apply_json_headers(&mut headers, c.get("headers"));
            }

            let (url, payload) = if target.provider_id == "gemini" {
                let raw_base = conn_base
                    .as_deref()
                    .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                    .unwrap_or("https://generativelanguage.googleapis.com/v1beta/models");
                let model_id = target
                    .upstream_model
                    .strip_prefix("models/")
                    .unwrap_or(&target.upstream_model);
                apply_auth_header(&mut headers, Some("x-goog-api-key"), rc.secret.as_deref());
                let p = json!({
                    "contents": [{ "parts": [{ "text": prompt }] }],
                    "generationConfig": { "responseModalities": ["TEXT", "IMAGE"] },
                });
                (
                    format!("{}/{model_id}:generateContent", raw_base.trim_end_matches('/')),
                    p,
                )
            } else if target.provider_id == "cloudflare-ai" {
                let account_id = rc
                    .connection
                    .as_ref()
                    .and_then(|c| c.get("providerSpecificData"))
                    .and_then(|d| d.get("accountId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let u = if let Some(ref b) = conn_base {
                    b.clone()
                } else {
                    if account_id.is_empty() {
                        last_error = "Cloudflare AI requires accountId in providerSpecificData".into();
                        last_status = 400;
                        continue;
                    }
                    let base = cfg
                        .and_then(|c| c.get("baseUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or("https://api.cloudflare.com/client/v4/accounts");
                    format!(
                        "{}/{account_id}/ai/run/{}",
                        base.trim_end_matches('/'),
                        target.upstream_model
                    )
                };
                apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                (u, json!({ "prompt": prompt }))
            } else if target.provider_id == "huggingface" {
                let mapped = cfg
                    .and_then(|c| c.get("modelMap"))
                    .and_then(|m| m.get(&target.upstream_model))
                    .and_then(Value::as_str)
                    .unwrap_or(&target.upstream_model);
                let base = conn_base
                    .as_deref()
                    .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                    .unwrap_or("https://router.huggingface.co");
                let u = if conn_base.is_some() {
                    join_endpoint(base, "/images/generations")
                } else {
                    format!("{}/{mapped}", base.trim_end_matches('/'))
                };
                apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                (u, json!({ "inputs": prompt }))
            } else {
                let u = if let Some(ref b) = conn_base {
                    join_endpoint(b, "/images/generations")
                } else if let Some(cfg_url) = cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str) {
                    cfg_url.to_string()
                } else {
                    "https://api.openai.com/v1/images/generations".to_string()
                };
                apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                let mut forward = body.clone();
                if let Some(map) = forward.as_object_mut() {
                    map.insert("model".into(), json!(target.upstream_model));
                }
                if let Some(fields) = cfg.and_then(|c| c.get("bodyFields")).and_then(Value::as_array) {
                    let mut filtered = Map::new();
                    for f in fields {
                        if let Some(k) = f.as_str()
                            && let Some(v) = forward.get(k)
                        {
                            filtered.insert(k.to_string(), v.clone());
                        }
                    }
                    (u, Value::Object(filtered))
                } else {
                    (u, forward)
                }
            };

            match client.post(&url).headers(headers).json(&payload).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let ctype = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if ctype.starts_with("image/") {
                        let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                        if want_binary {
                            return Response::new(bytes).with_header("content-type", ctype);
                        }
                        let b64 = BASE64.encode(&bytes);
                        return Response::new(Json(json!({
                            "created": chrono::Utc::now().timestamp(),
                            "data": [{ "b64_json": b64 }],
                        })));
                    }
                    let raw_json: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                    let normalized = normalize_image_response(raw_json, prompt);
                    if want_binary
                        && let Some(b64) = normalized.pointer("/data/0/b64_json").and_then(Value::as_str)
                        && let Ok(bytes) = BASE64.decode(b64)
                    {
                        return Response::new(bytes).with_header("content-type", "image/png");
                    }
                    return Response::new(Json(normalized));
                }
                Ok(resp) => {
                    last_status = resp.status().as_u16();
                    let raw = resp.text().await.unwrap_or_default();
                    last_error = extract_upstream_err(&raw, last_status);
                }
                Err(err) => {
                    last_status = 502;
                    last_error = format!("Image request failed: {err}");
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

fn normalize_image_response(data: Value, prompt: &str) -> Value {
    if data.get("data").is_some_and(Value::is_array) {
        return data;
    }
    if let Some(parts) = data.pointer("/candidates/0/content/parts").and_then(Value::as_array) {
        let images: Vec<Value> = parts
            .iter()
            .filter_map(|p| p.pointer("/inlineData/data").and_then(Value::as_str))
            .map(|b64| json!({ "b64_json": b64 }))
            .collect();
        return json!({
            "created": chrono::Utc::now().timestamp(),
            "data": if images.is_empty() { vec![json!({ "b64_json": "", "revised_prompt": prompt })] } else { images },
        });
    }
    if let Some(img) = data.pointer("/result/image").and_then(Value::as_str) {
        return json!({
            "created": chrono::Utc::now().timestamp(),
            "data": [{ "b64_json": img }],
        });
    }
    data
}

// ── Feature 3: Video ────────────────────────────────────────────────────────

pub async fn videos(request: Request, action: &str) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(chat::error_json(400, "Missing required field: model"));
    };
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_videos(&model_str, &body, action, pinned.as_deref()).await)
}

async fn dispatch_videos(model_str: &str, body: &Value, action: &str, pinned: Option<&str>) -> Response {
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }

    let mut last_error = String::from("All video attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "videoConfig"));
        let conns = resolve_connections(target, pinned, "videoConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            if cfg.and_then(|c| c.get("executorDriven")).and_then(Value::as_bool) == Some(true) && conn_base.is_none() {
                last_error = format!("Provider '{}' requires a browser executor", target.provider_id);
                last_status = 400;
                continue;
            }
            let client = http_client(rc.proxy_url.as_deref(), 120);
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            if let Some(c) = cfg {
                apply_json_headers(&mut headers, c.get("headers"));
            }
            apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());

            let (url, payload) = if target.provider_id == "vertex" {
                let data = rc.connection.as_ref().and_then(|c| c.get("providerSpecificData"));
                let project = data
                    .and_then(|d| d.get("projectId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let location = data
                    .and_then(|d| d.get("location"))
                    .and_then(Value::as_str)
                    .unwrap_or("us-central1");
                if project.is_empty() && conn_base.is_none() {
                    last_error = "Vertex video requires projectId in providerSpecificData".into();
                    last_status = 400;
                    continue;
                }
                let host = conn_base.unwrap_or_else(|| format!("https://{location}-aiplatform.googleapis.com"));
                let u = format!(
                    "{}/v1/projects/{project}/locations/{location}/publishers/google/models/{}:predictLongRunning",
                    host.trim_end_matches('/'),
                    target.upstream_model
                );
                let prompt = body.get("prompt").and_then(Value::as_str).unwrap_or("");
                (u, json!({ "instances": [{ "prompt": prompt }] }))
            } else if target.provider_id == "openrouter" {
                let u = conn_base
                    .map(|b| {
                        if b.ends_with("/videos") {
                            b
                        } else {
                            join_endpoint(&b, "/videos")
                        }
                    })
                    .or_else(|| {
                        cfg.and_then(|c| c.get("baseUrl"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "https://openrouter.ai/api/v1/videos".to_string());
                let mut forward = body.clone();
                if let Some(map) = forward.as_object_mut() {
                    map.insert("model".into(), json!(target.upstream_model));
                }
                (u, forward)
            } else {
                let u = if let Some(ref b) = conn_base {
                    let t = b.trim_end_matches('/');
                    if t.ends_with("/videos") {
                        format!("{t}/{action}")
                    } else {
                        join_endpoint(t, &format!("/videos/{action}"))
                    }
                } else if let Some(cfg_url) = cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str) {
                    format!("{}/{action}", cfg_url.trim_end_matches('/'))
                } else {
                    format!("https://api.openai.com/v1/videos/{action}")
                };
                let mut forward = body.clone();
                if let Some(map) = forward.as_object_mut() {
                    map.insert("model".into(), json!(target.upstream_model));
                }
                (u, forward)
            };

            match client.post(&url).headers(headers).json(&payload).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let mut out: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                    if target.provider_id == "vertex"
                        && let Some(op_name) = out.get("name").and_then(Value::as_str)
                    {
                        let encoded = BASE64_URL.encode(op_name.as_bytes());
                        out = json!({
                            "id": encoded,
                            "object": "video.generation",
                            "status": "queued",
                            "provider": "vertex",
                            "model": target.model_id,
                        });
                    }
                    if let Some(id) = out.get("id").and_then(Value::as_str) {
                        let _ = kv::put("videoJobs", id, &out).await;
                    }
                    return Response::new(Json(out));
                }
                Ok(resp) => {
                    last_status = resp.status().as_u16();
                    let raw = resp.text().await.unwrap_or_default();
                    last_error = extract_upstream_err(&raw, last_status);
                }
                Err(err) => {
                    last_status = 502;
                    last_error = format!("Video request failed: {err}");
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

pub async fn video_show(id: String, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    match kv::get("videoJobs", &id).await? {
        Some(job) => Ok(Response::new(Json(job))),
        None => Ok(Response::new(Json(json!({
            "error": { "message": "Video not found", "type": "invalid_request_error", "code": "not_found" }
        })))
        .with_status(404)),
    }
}

// ── Feature 4: TTS ──────────────────────────────────────────────────────────

fn tts_http_response(bytes: Vec<u8>, format: &str, want_json: bool) -> Response {
    if want_json {
        return Response::new(Json(json!({
            "audio": BASE64.encode(&bytes),
            "format": format,
        })));
    }
    Response::new(bytes).with_header("content-type", format!("audio/{format}"))
}

fn wrap_pcm_as_wav(pcm: &[u8], sample_rate: u32, channels: u16, bits_per_sample: u16) -> Vec<u8> {
    let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample) / 8;
    let block_align = channels * bits_per_sample / 8;
    let data_len = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits_per_sample.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

fn split_tts_chunks(text: &str, max_len: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.len() + word.len() + 1 > max_len && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    if chunks.is_empty() && !text.is_empty() {
        chunks.push(text.chars().take(max_len).collect());
    }
    chunks
}

fn parse_model_voice<'a>(model_id: &'a str, default_model: &'a str, default_voice: &'a str) -> (&'a str, &'a str) {
    if let Some((m, v)) = model_id.split_once('/') {
        (
            if m.is_empty() { default_model } else { m },
            if v.is_empty() { default_voice } else { v },
        )
    } else if model_id.is_empty() {
        (default_model, default_voice)
    } else {
        (default_model, model_id)
    }
}

pub async fn audio_speech(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(chat::error_json(400, "Missing required field: model"));
    };
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    let input = body
        .get("input")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if input.is_empty() {
        return Ok(chat::error_json(400, "Missing required field: input"));
    }
    let want_json = query_param(&request, "response_format").as_deref() == Some("json")
        || body.get("response_format").and_then(Value::as_str) == Some("json");
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_tts(&model_str, &input, &body, want_json, pinned.as_deref()).await)
}

async fn dispatch_tts(model_str: &str, input: &str, body: &Value, want_json: bool, pinned: Option<&str>) -> Response {
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }

    let mut last_error = String::from("All TTS attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "ttsConfig"));
        let conns = resolve_connections(target, pinned, "ttsConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let client = http_client(rc.proxy_url.as_deref(), 45);
            let body_voice = body.get("voice").and_then(Value::as_str).unwrap_or("");

            match target.provider_id.as_str() {
                "google-tts" => {
                    let lang = if !target.model_id.is_empty() {
                        target.model_id.as_str()
                    } else if !body_voice.is_empty() {
                        body_voice
                    } else {
                        "en"
                    };
                    let mut audio = Vec::new();
                    let mut failed = None;
                    for chunk in split_tts_chunks(input, 200) {
                        let encoded: String = url::form_urlencoded::byte_serialize(chunk.as_bytes()).collect();
                        let u = format!(
                            "https://translate.google.com/translate_tts?ie=UTF-8&client=tw-ob&tl={lang}&q={encoded}"
                        );
                        match client
                            .get(&u)
                            .header(
                                "user-agent",
                                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
                            )
                            .send()
                            .await
                        {
                            Ok(resp) if resp.status().is_success() => {
                                audio.extend_from_slice(&resp.bytes().await.unwrap_or_default());
                            }
                            Ok(resp) => {
                                failed = Some((resp.status().as_u16(), format!("Google TTS returned {}", resp.status())));
                                break;
                            }
                            Err(err) => {
                                failed = Some((502, format!("Google TTS failed: {err}")));
                                break;
                            }
                        }
                    }
                    if let Some((st, msg)) = failed {
                        last_status = st;
                        last_error = msg;
                        continue;
                    }
                    return tts_http_response(audio, "mp3", want_json);
                }
                "local-device" => {
                    let voice = if !target.model_id.is_empty() {
                        &target.model_id
                    } else {
                        "en"
                    };
                    let out_path = format!("/tmp/9router-tts-{}.wav", uuid::Uuid::new_v4().simple());
                    let cmd = tokio::process::Command::new("espeak-ng")
                        .args(["-v", voice, "-w", &out_path, input])
                        .output()
                        .await;
                    match cmd {
                        Ok(o) if o.status.success() => {
                            let bytes = tokio::fs::read(&out_path).await.unwrap_or_default();
                            let _ = tokio::fs::remove_file(&out_path).await;
                            return tts_http_response(bytes, "wav", want_json);
                        }
                        _ => {
                            last_status = 502;
                            last_error = "Local TTS failed (install espeak-ng on Linux)".into();
                            continue;
                        }
                    }
                }
                "gemini" => {
                    let default_model = "gemini-2.5-flash-preview-tts";
                    let (tts_model, voice) = parse_model_voice(&target.model_id, default_model, "Kore");
                    let raw_base = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://generativelanguage.googleapis.com/v1beta/models");
                    let u = format!("{}/{tts_model}:generateContent", raw_base.trim_end_matches('/'));
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("x-goog-api-key"), rc.secret.as_deref());
                    let p = json!({
                        "contents": [{ "parts": [{ "text": input }] }],
                        "generationConfig": {
                            "responseModalities": ["AUDIO"],
                            "speechConfig": {
                                "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice } }
                            }
                        }
                    });
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                            if let Some(b64) = data
                                .pointer("/candidates/0/content/parts/0/inlineData/data")
                                .and_then(Value::as_str)
                                && let Ok(pcm) = BASE64.decode(b64)
                            {
                                let wav = wrap_pcm_as_wav(&pcm, 24000, 1, 16);
                                return tts_http_response(wav, "wav", want_json);
                            }
                            last_error = "Gemini TTS returned no audio".into();
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("Gemini TTS failed: {err}");
                        }
                    }
                }
                "elevenlabs" => {
                    let (tts_model, voice_id) = parse_model_voice(
                        &target.model_id,
                        "eleven_flash_v2_5",
                        if body_voice.is_empty() {
                            "JBFqnCBsd6RMkjVDRZzb"
                        } else {
                            body_voice
                        },
                    );
                    let base = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://api.elevenlabs.io/v1/text-to-speech");
                    let u = format!("{}/{voice_id}?output_format=mp3_44100_128", base.trim_end_matches('/'));
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("xi-api-key"), rc.secret.as_deref());
                    let p = json!({ "text": input, "model_id": tts_model });
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            return tts_http_response(bytes, "mp3", want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("ElevenLabs TTS failed: {err}");
                        }
                    }
                }
                "deepgram" => {
                    let model = if target.model_id.is_empty() {
                        "aura-asteria-en"
                    } else {
                        &target.model_id
                    };
                    let base = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://api.deepgram.com/v1/speak");
                    let u = format!("{base}?model={model}");
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("token"), rc.secret.as_deref());
                    match client
                        .post(&u)
                        .headers(headers)
                        .json(&json!({ "text": input }))
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => {
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            return tts_http_response(bytes, "mp3", want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("Deepgram TTS failed: {err}");
                        }
                    }
                }
                "openrouter" | "xiaomi-mimo" => {
                    let default_model = cfg
                        .and_then(|c| c.get("defaultModel"))
                        .and_then(Value::as_str)
                        .unwrap_or("openai/gpt-4o-mini-tts");
                    let (tts_model, voice) = parse_model_voice(&target.model_id, default_model, "alloy");
                    let u = conn_base
                        .as_deref()
                        .map(|b| join_endpoint(b, "/chat/completions"))
                        .or_else(|| {
                            cfg.and_then(|c| c.get("baseUrl"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .unwrap_or_else(|| "https://openrouter.ai/api/v1/chat/completions".to_string());
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    if let Some(c) = cfg {
                        apply_json_headers(&mut headers, c.get("headers"));
                    }
                    apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                    let fmt = if target.provider_id == "xiaomi-mimo" {
                        "wav"
                    } else {
                        "mp3"
                    };
                    let p = if target.provider_id == "xiaomi-mimo" {
                        json!({
                            "model": tts_model,
                            "stream": false,
                            "messages": [{ "role": "assistant", "content": input }],
                            "audio": { "format": fmt, "voice": voice }
                        })
                    } else {
                        json!({
                            "model": tts_model,
                            "stream": false,
                            "modalities": ["text", "audio"],
                            "messages": [{ "role": "user", "content": input }],
                            "audio": { "format": fmt, "voice": voice }
                        })
                    };
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                            if let Some(b64) = data.pointer("/choices/0/message/audio/data").and_then(Value::as_str)
                                && let Ok(bytes) = BASE64.decode(b64)
                            {
                                return tts_http_response(bytes, fmt, want_json);
                            }
                            last_error = format!("{} TTS returned no audio", target.provider_id);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("{} TTS failed: {err}", target.provider_id);
                        }
                    }
                }
                "edge-tts" => {
                    let voice_id = if target.model_id.is_empty() {
                        "en-US-AriaNeural"
                    } else {
                        &target.model_id
                    };
                    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
                    let page_res = client
                        .get("https://www.bing.com/translator")
                        .header("user-agent", ua)
                        .header("accept-language", "en-US,en;q=0.9")
                        .send()
                        .await;
                    let Ok(page) = page_res else {
                        last_status = 502;
                        last_error = "Edge TTS failed to fetch Bing translator page".into();
                        continue;
                    };
                    let cookie = page
                        .headers()
                        .get_all(reqwest::header::SET_COOKIE)
                        .iter()
                        .filter_map(|v| v.to_str().ok())
                        .filter_map(|s| s.split(';').next())
                        .collect::<Vec<_>>()
                        .join("; ");
                    let html = page.text().await.unwrap_or_default();
                    let Some(idx) = html.find("params_AbusePreventionHelper") else {
                        last_status = 502;
                        last_error = "Edge TTS failed to parse Bing token".into();
                        continue;
                    };
                    let tail = &html[idx..];
                    let Some(open) = tail.find('[') else {
                        last_status = 502;
                        last_error = "Edge TTS failed to parse Bing token array".into();
                        continue;
                    };
                    let arr_tail = &tail[open + 1..];
                    let mut parts = arr_tail.splitn(3, ',');
                    let key = parts.next().unwrap_or("").trim();
                    let token = parts.next().unwrap_or("").trim().trim_matches('"');
                    let xml_lang = voice_id.split('-').take(2).collect::<Vec<_>>().join("-");
                    let gender = if voice_id.to_ascii_lowercase().contains("male")
                        && !voice_id.to_ascii_lowercase().contains("female")
                    {
                        "Male"
                    } else {
                        "Female"
                    };
                    let escaped = input
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                        .replace('"', "&quot;")
                        .replace('\'', "&apos;");
                    let ssml = format!(
                        "<speak version='1.0' xml:lang='{xml_lang}'><voice xml:lang='{xml_lang}' xml:gender='{gender}' name='{voice_id}'><prosody rate='0.00%'>{escaped}</prosody></voice></speak>"
                    );
                    let mut req = client
                        .post("https://www.bing.com/tfettts?isVertical=1&&IG=1&IID=translator.5023&SFX=1")
                        .header("user-agent", ua)
                        .header("accept", "*/*")
                        .header("origin", "https://www.bing.com")
                        .header("referer", "https://www.bing.com/translator")
                        .form(&[("ssml", ssml.as_str()), ("token", token), ("key", key)]);
                    if !cookie.is_empty() {
                        req = req.header("cookie", cookie);
                    }
                    match req.send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            if bytes.len() < 128 {
                                last_status = 502;
                                last_error = "Edge TTS returned empty audio".into();
                                continue;
                            }
                            return tts_http_response(bytes, "mp3", want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("Edge TTS failed: {err}");
                        }
                    }
                }
                "minimax" | "minimax-cn" => {
                    let default_model = cfg
                        .and_then(|c| c.get("defaultModel"))
                        .and_then(Value::as_str)
                        .unwrap_or("speech-02-hd");
                    let (tts_model, voice_id) = parse_model_voice(
                        &target.model_id,
                        default_model,
                        if body_voice.is_empty() {
                            "English_expressive_narrator"
                        } else {
                            body_voice
                        },
                    );
                    let default_url = if target.provider_id == "minimax-cn" {
                        "https://api.minimaxi.com/v1/t2a_v2"
                    } else {
                        "https://api.minimax.io/v1/t2a_v2"
                    };
                    let u = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or(default_url)
                        .to_string();
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                    let p = json!({
                        "model": tts_model,
                        "text": input,
                        "voice_setting": { "voice_id": voice_id },
                    });
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                            if let Some(hex_audio) = data.pointer("/data/audio").and_then(Value::as_str)
                                && let Ok(bytes) = hex::decode(hex_audio)
                            {
                                return tts_http_response(bytes, "mp3", want_json);
                            }
                            last_error = "MiniMax TTS returned no valid hex audio".into();
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("MiniMax TTS failed: {err}");
                        }
                    }
                }
                "fish-audio" => {
                    let (tts_model, voice_id) = parse_model_voice(&target.model_id, "s2.1-pro-free", body_voice);
                    let u = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://api.fish.audio/v1/tts")
                        .to_string();
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    if let Ok(hv) = HeaderValue::from_str(tts_model) {
                        headers.insert("model", hv);
                    }
                    apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                    let mut p = json!({ "text": input, "format": "mp3" });
                    if !voice_id.is_empty() {
                        p["reference_id"] = json!(voice_id);
                    }
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            return tts_http_response(bytes, "mp3", want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("Fish Audio TTS failed: {err}");
                        }
                    }
                }
                "inworld" => {
                    let (tts_model, voice_id) = parse_model_voice(
                        &target.model_id,
                        "inworld-tts-1.5-mini",
                        if body_voice.is_empty() { "Alex" } else { body_voice },
                    );
                    let u = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://api.inworld.ai/tts/v1/voice")
                        .to_string();
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("basic"), rc.secret.as_deref());
                    let p = json!({ "text": input, "voiceId": voice_id, "modelId": tts_model });
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                            if let Some(b64) = data.get("audioContent").and_then(Value::as_str)
                                && let Ok(bytes) = BASE64.decode(b64)
                            {
                                return tts_http_response(bytes, "mp3", want_json);
                            }
                            last_error = "Inworld TTS returned no audioContent".into();
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("Inworld TTS failed: {err}");
                        }
                    }
                }
                "hyperbolic" => {
                    let u = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://api.hyperbolic.xyz/v1/audio/generation")
                        .to_string();
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                    match client
                        .post(&u)
                        .headers(headers)
                        .json(&json!({ "text": input }))
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => {
                            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                            if let Some(b64) = data.get("audio").and_then(Value::as_str)
                                && let Ok(bytes) = BASE64.decode(b64)
                            {
                                return tts_http_response(bytes, "mp3", want_json);
                            }
                            last_error = "Hyperbolic TTS returned no audio".into();
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("Hyperbolic TTS failed: {err}");
                        }
                    }
                }
                "nvidia" => {
                    let (tts_model, voice_id) = parse_model_voice(
                        &target.model_id,
                        "nvidia/magpie-tts",
                        if body_voice.is_empty() { "default" } else { body_voice },
                    );
                    let u = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://integrate.api.nvidia.com/v1/audio/speech")
                        .to_string();
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                    let p = json!({ "input": { "text": input }, "voice": voice_id, "model": tts_model });
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            return tts_http_response(bytes, "wav", want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("NVIDIA TTS failed: {err}");
                        }
                    }
                }
                "huggingface" => {
                    let model_id = if target.model_id.is_empty() {
                        "facebook/mms-tts-eng"
                    } else {
                        &target.model_id
                    };
                    if model_id.contains("..") {
                        last_status = 400;
                        last_error = "Invalid HuggingFace model ID".into();
                        continue;
                    }
                    let base = conn_base
                        .as_deref()
                        .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                        .unwrap_or("https://router.huggingface.co/hf-inference/models");
                    let u = format!("{}/{model_id}", base.trim_end_matches('/'));
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    apply_auth_header(&mut headers, Some("bearer"), rc.secret.as_deref());
                    match client
                        .post(&u)
                        .headers(headers)
                        .json(&json!({ "inputs": input }))
                        .send()
                        .await
                    {
                        Ok(resp) if resp.status().is_success() => {
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            return tts_http_response(bytes, "wav", want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("HuggingFace TTS failed: {err}");
                        }
                    }
                }
                _ => {
                    let default_model = cfg
                        .and_then(|c| c.get("defaultModel"))
                        .and_then(Value::as_str)
                        .unwrap_or("gpt-4o-mini-tts");
                    let (tts_model, voice) = parse_model_voice(
                        &target.model_id,
                        default_model,
                        if body_voice.is_empty() { "alloy" } else { body_voice },
                    );
                    let u = if let Some(ref b) = conn_base {
                        join_endpoint(b, "/audio/speech")
                    } else if let Some(cfg_url) = cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str) {
                        cfg_url.to_string()
                    } else {
                        "https://api.openai.com/v1/audio/speech".to_string()
                    };
                    let mut headers = HeaderMap::new();
                    headers.insert("content-type", HeaderValue::from_static("application/json"));
                    let auth_hdr = cfg.and_then(|c| c.get("authHeader")).and_then(Value::as_str);
                    apply_auth_header(&mut headers, auth_hdr, rc.secret.as_deref());
                    let p = json!({
                        "model": tts_model,
                        "voice": voice,
                        "input": input,
                    });
                    match client.post(&u).headers(headers).json(&p).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let ctype = resp
                                .headers()
                                .get(reqwest::header::CONTENT_TYPE)
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if ctype.contains("application/json") {
                                let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                                if let Some(b64) = data.get("audio").and_then(Value::as_str)
                                    && let Ok(bytes) = BASE64.decode(b64)
                                {
                                    let fmt = data.get("format").and_then(Value::as_str).unwrap_or("mp3");
                                    return tts_http_response(bytes, fmt, want_json);
                                }
                                return Response::new(Json(data));
                            }
                            let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                            let fmt = if ctype.contains("wav") { "wav" } else { "mp3" };
                            return tts_http_response(bytes, fmt, want_json);
                        }
                        Ok(resp) => {
                            last_status = resp.status().as_u16();
                            let raw = resp.text().await.unwrap_or_default();
                            last_error = extract_upstream_err(&raw, last_status);
                        }
                        Err(err) => {
                            last_status = 502;
                            last_error = format!("TTS request failed: {err}");
                        }
                    }
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

fn group_voices_by_lang(voices: Vec<Value>) -> Value {
    let mut by_lang: BTreeMap<String, Value> = BTreeMap::new();
    for v in &voices {
        let code = v.get("lang").and_then(Value::as_str).unwrap_or("en").to_string();
        let lang_name = v.get("langName").and_then(Value::as_str).unwrap_or(&code).to_string();
        let entry = by_lang
            .entry(code.clone())
            .or_insert_with(|| json!({ "code": code, "name": lang_name, "voices": [] }));
        if let Some(arr) = entry.get_mut("voices").and_then(Value::as_array_mut) {
            arr.push(v.clone());
        }
    }
    let languages: Vec<Value> = by_lang.values().cloned().collect();
    let by_lang_obj: Map<String, Value> = by_lang.into_iter().collect();
    json!({
        "voices": voices,
        "languages": languages,
        "byLang": Value::Object(by_lang_obj),
    })
}

pub async fn list_tts_voices(provider: &str, lang_filter: Option<&str>) -> Value {
    match provider {
        "edge-tts" => {
            let client = http_client(None, 15);
            let url = "https://speech.platform.bing.com/consumer/speech/synthesize/readaloud/voices/list?trustedclienttoken=6A5AA1D4EAFF4E9FB37E23D68491D6F4";
            match client.get(url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let raw: Vec<Value> = resp.json().await.unwrap_or_default();
                    let voices: Vec<Value> = raw
                        .into_iter()
                        .filter_map(|v| {
                            let id = v.get("ShortName").and_then(Value::as_str)?;
                            let locale = v.get("Locale").and_then(Value::as_str).unwrap_or("en-US");
                            let lang = locale.split('-').next().unwrap_or("en");
                            if let Some(f) = lang_filter
                                && lang != f
                            {
                                return None;
                            }
                            let name = v
                                .get("FriendlyName")
                                .and_then(Value::as_str)
                                .unwrap_or(id)
                                .replace("Microsoft ", "")
                                .replace(" Online (Natural) - ", " (");
                            Some(json!({
                                "id": id,
                                "name": name,
                                "locale": locale,
                                "lang": lang,
                                "langName": lang,
                                "gender": v.get("Gender").and_then(Value::as_str).unwrap_or(""),
                            }))
                        })
                        .collect();
                    group_voices_by_lang(voices)
                }
                Ok(resp) => json!({ "error": format!("Edge TTS voices failed: {}", resp.status()) }),
                Err(err) => json!({ "error": format!("Edge TTS voices failed: {err}") }),
            }
        }
        "local-device" => {
            let voices = vec![
                json!({ "id": "en", "name": "English (espeak-ng)", "locale": "en-US", "lang": "en", "langName": "English", "gender": "" }),
                json!({ "id": "id", "name": "Indonesian (espeak-ng)", "locale": "id-ID", "lang": "id", "langName": "Indonesian", "gender": "" }),
            ];
            group_voices_by_lang(voices)
        }
        "elevenlabs" => list_elevenlabs_voices(lang_filter).await,
        _ => json!({ "error": format!("Provider '{provider}' does not support voice listing") }),
    }
}

pub async fn list_elevenlabs_voices(lang_filter: Option<&str>) -> Value {
    let conns = provider_store::list_by_provider("elevenlabs").await.unwrap_or_default();
    let api_key = conns
        .iter()
        .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
        .and_then(chat::connection_secret_of);
    let Some(key) = api_key else {
        return json!({ "error": "No ElevenLabs connection found" });
    };
    let client = http_client(None, 15);
    match client
        .get("https://api.elevenlabs.io/v1/voices")
        .header("xi-api-key", key)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            let voices: Vec<Value> = data
                .get("voices")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| {
                    let id = v.get("voice_id").and_then(Value::as_str)?;
                    let lang = v
                        .pointer("/labels/language")
                        .and_then(Value::as_str)
                        .unwrap_or("en")
                        .split('-')
                        .next()
                        .unwrap_or("en");
                    if let Some(f) = lang_filter
                        && lang != f
                    {
                        return None;
                    }
                    Some(json!({
                        "id": id,
                        "name": v.get("name").and_then(Value::as_str).unwrap_or(id),
                        "lang": lang,
                        "langName": lang,
                        "gender": v.pointer("/labels/gender").and_then(Value::as_str).unwrap_or(""),
                    }))
                })
                .collect();
            group_voices_by_lang(voices)
        }
        Ok(resp) => json!({ "error": format!("ElevenLabs API {}", resp.status()) }),
        Err(err) => json!({ "error": format!("ElevenLabs voices failed: {err}") }),
    }
}

pub async fn list_elevenlabs_models() -> Value {
    let conns = provider_store::list_by_provider("elevenlabs").await.unwrap_or_default();
    let api_key = conns
        .iter()
        .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
        .and_then(chat::connection_secret_of);
    let Some(key) = api_key else {
        return json!({ "error": "No ElevenLabs connection found" });
    };
    let client = http_client(None, 15);
    match client
        .get("https://api.elevenlabs.io/v1/models")
        .header("xi-api-key", key)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let list: Vec<Value> = resp.json().await.unwrap_or_default();
            let models: Vec<Value> = list
                .into_iter()
                .filter(|m| m.get("can_do_text_to_speech").and_then(Value::as_bool) == Some(true))
                .filter_map(|m| {
                    let id = m.get("model_id").and_then(Value::as_str)?;
                    Some(json!({
                        "id": id,
                        "name": m.get("name").and_then(Value::as_str).unwrap_or(id),
                        "type": "tts",
                    }))
                })
                .collect();
            json!({ "source": "live", "models": models })
        }
        Ok(resp) => json!({ "error": format!("ElevenLabs models API {}", resp.status()) }),
        Err(err) => json!({ "error": format!("ElevenLabs models failed: {err}") }),
    }
}

pub async fn list_deepgram_voices(lang_filter: Option<&str>) -> Value {
    let voices = vec![
        json!({ "id": "aura-asteria-en", "name": "Asteria (en)", "lang": "en", "langName": "English", "gender": "Female" }),
        json!({ "id": "aura-luna-en", "name": "Luna (en)", "lang": "en", "langName": "English", "gender": "Female" }),
        json!({ "id": "aura-orion-en", "name": "Orion (en)", "lang": "en", "langName": "English", "gender": "Male" }),
        json!({ "id": "aura-arcas-en", "name": "Arcas (en)", "lang": "en", "langName": "English", "gender": "Male" }),
    ];
    let filtered = if let Some(f) = lang_filter {
        voices
            .into_iter()
            .filter(|v| v.get("lang").and_then(Value::as_str) == Some(f))
            .collect()
    } else {
        voices
    };
    group_voices_by_lang(filtered)
}

pub async fn list_inworld_voices(lang_filter: Option<&str>) -> Value {
    let conns = provider_store::list_by_provider("inworld").await.unwrap_or_default();
    let api_key = conns
        .iter()
        .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
        .and_then(chat::connection_secret_of);
    let Some(key) = api_key else {
        return json!({ "error": "No Inworld connection found" });
    };
    let client = http_client(None, 15);
    match client
        .get("https://api.inworld.ai/tts/v1/voices")
        .header("authorization", format!("Basic {key}"))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            let voices: Vec<Value> = data
                .get("voices")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| {
                    let id = v.get("voiceId").and_then(Value::as_str)?;
                    let lang = v
                        .get("languages")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                        .unwrap_or("en");
                    if let Some(f) = lang_filter
                        && lang != f
                    {
                        return None;
                    }
                    Some(json!({
                        "id": id,
                        "name": v.get("displayName").and_then(Value::as_str).unwrap_or(id),
                        "lang": lang,
                        "langName": lang,
                        "gender": v.get("gender").and_then(Value::as_str).unwrap_or(""),
                    }))
                })
                .collect();
            group_voices_by_lang(voices)
        }
        Ok(resp) => json!({ "error": format!("Inworld API {}", resp.status()) }),
        Err(err) => json!({ "error": format!("Inworld voices failed: {err}") }),
    }
}

pub async fn list_minimax_voices(provider: &str, _lang_filter: Option<&str>) -> Value {
    let prov = if provider == "minimax-cn" {
        "minimax-cn"
    } else {
        "minimax"
    };
    let conns = provider_store::list_by_provider(prov).await.unwrap_or_default();
    let api_key = conns
        .iter()
        .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
        .and_then(chat::connection_secret_of);
    let Some(key) = api_key else {
        return json!({ "error": format!("No {prov} connection found") });
    };
    let endpoint = if prov == "minimax-cn" {
        "https://api.minimaxi.com/v1/get_voice"
    } else {
        "https://api.minimax.io/v1/get_voice"
    };
    let client = http_client(None, 15);
    match client
        .post(endpoint)
        .header("authorization", format!("Bearer {key}"))
        .json(&json!({ "voice_type": "all" }))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            let mut voices = Vec::new();
            for group in ["system_voice", "voice_cloning", "voice_generation", "music_generation"] {
                if let Some(arr) = data.get(group).and_then(Value::as_array) {
                    for item in arr {
                        if let Some(id) = item
                            .get("voice_id")
                            .or_else(|| item.get("voiceId"))
                            .and_then(Value::as_str)
                        {
                            let lang = id.split('_').next().unwrap_or("Custom");
                            voices.push(json!({
                                "id": id,
                                "name": item.get("voice_name").or_else(|| item.get("voiceName")).and_then(Value::as_str).unwrap_or(id),
                                "lang": lang,
                                "langName": lang,
                            }));
                        }
                    }
                }
            }
            group_voices_by_lang(voices)
        }
        Ok(resp) => json!({ "error": format!("MiniMax API {}", resp.status()) }),
        Err(err) => json!({ "error": format!("MiniMax voices failed: {err}") }),
    }
}

// ── Feature 5: STT ──────────────────────────────────────────────────────────

#[laravel::input]
#[validate(anyone)]
pub struct SttForm {
    pub model: Option<String>,
    pub file: Option<UploadedFile>,
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub response_format: Option<String>,
    pub temperature: Option<String>,
}

pub async fn audio_transcriptions(input: ValidRequest<SttForm>) -> laravel::Result<Response> {
    let (form, request) = input.into_parts();
    let model_str = form.model.unwrap_or_default().trim().to_string();
    if model_str.is_empty() {
        return Ok(chat::error_json(400, "Missing required field: model"));
    }
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    let Some(file) = form.file else {
        return Ok(chat::error_json(400, "Missing required field: file"));
    };
    let filename = file.client_name().to_string();
    let mime = file
        .content_type()
        .or_else(|| file.client_content_type())
        .unwrap_or("audio/wav")
        .to_string();
    let bytes = file.bytes().await.unwrap_or_default().to_vec();
    if bytes.is_empty() {
        return Ok(chat::error_json(400, "Uploaded audio file is empty"));
    }
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_stt(
        &model_str,
        bytes,
        &filename,
        &mime,
        form.language.as_deref(),
        form.prompt.as_deref(),
        form.response_format.as_deref(),
        form.temperature.as_deref(),
        pinned.as_deref(),
    )
    .await)
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_stt(
    model_str: &str,
    bytes: Vec<u8>,
    filename: &str,
    mime: &str,
    language: Option<&str>,
    prompt: Option<&str>,
    response_format: Option<&str>,
    temperature: Option<&str>,
    pinned: Option<&str>,
) -> Response {
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }

    let mut last_error = String::from("All STT attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "sttConfig"));
        let conns = resolve_connections(target, pinned, "sttConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let client = http_client(rc.proxy_url.as_deref(), 90);
            let mut headers = HeaderMap::new();
            let auth_hdr = cfg.and_then(|c| c.get("authHeader")).and_then(Value::as_str);
            apply_auth_header(&mut headers, auth_hdr, rc.secret.as_deref());

            let fmt = cfg
                .and_then(|c| c.get("format"))
                .and_then(Value::as_str)
                .unwrap_or("openai");
            let resp_res = if fmt == "deepgram" {
                let base = conn_base
                    .as_deref()
                    .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                    .unwrap_or("https://api.deepgram.com/v1/listen");
                let mut u = format!(
                    "{base}?model={}&smart_format=true&punctuate=true",
                    target.upstream_model
                );
                if let Some(lang) = language.filter(|s| !s.is_empty()) {
                    u.push_str(&format!("&language={lang}"));
                } else {
                    u.push_str("&detect_language=true");
                }
                if let Ok(hv) = HeaderValue::from_str(mime) {
                    headers.insert("content-type", hv);
                }
                client.post(&u).headers(headers).body(bytes.clone()).send().await
            } else if fmt == "gemini-stt" {
                let raw_base = conn_base
                    .as_deref()
                    .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                    .unwrap_or("https://generativelanguage.googleapis.com/v1beta/models");
                let u = format!(
                    "{}/{}:generateContent",
                    raw_base.trim_end_matches('/'),
                    target.upstream_model
                );
                headers.insert("content-type", HeaderValue::from_static("application/json"));
                let p = json!({
                    "contents": [{
                        "parts": [
                            { "text": "Transcribe the following audio verbatim." },
                            { "inlineData": { "mimeType": mime, "data": BASE64.encode(&bytes) } }
                        ]
                    }]
                });
                client.post(&u).headers(headers).json(&p).send().await
            } else {
                let u = if let Some(ref b) = conn_base {
                    join_endpoint(b, "/audio/transcriptions")
                } else if let Some(cfg_url) = cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str) {
                    cfg_url.to_string()
                } else {
                    "https://api.openai.com/v1/audio/transcriptions".to_string()
                };
                let part = reqwest::multipart::Part::bytes(bytes.clone())
                    .file_name(filename.to_string())
                    .mime_str(mime)
                    .unwrap_or_else(|_| reqwest::multipart::Part::bytes(bytes.clone()).file_name(filename.to_string()));
                let mut mp = reqwest::multipart::Form::new().part("file", part);
                if fmt == "elevenlabs-stt" {
                    mp = mp.text("model_id", target.upstream_model.clone());
                    if let Some(l) = language.filter(|s| !s.is_empty()) {
                        mp = mp.text("language_code", l.to_string());
                    }
                } else {
                    mp = mp.text("model", target.upstream_model.clone());
                    if let Some(l) = language.filter(|s| !s.is_empty()) {
                        mp = mp.text("language", l.to_string());
                    }
                    if let Some(pr) = prompt.filter(|s| !s.is_empty()) {
                        mp = mp.text("prompt", pr.to_string());
                    }
                    if let Some(rf) = response_format.filter(|s| !s.is_empty()) {
                        mp = mp.text("response_format", rf.to_string());
                    }
                    if let Some(t) = temperature.filter(|s| !s.is_empty()) {
                        mp = mp.text("temperature", t.to_string());
                    }
                }
                client.post(&u).headers(headers).multipart(mp).send().await
            };

            match resp_res {
                Ok(resp) if resp.status().is_success() => {
                    let ctype = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if ctype.contains("application/json") {
                        let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                        if fmt == "deepgram" {
                            let text = data
                                .pointer("/results/channels/0/alternatives/0/transcript")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            return Response::new(Json(json!({ "text": text })));
                        }
                        if fmt == "gemini-stt" {
                            let text = data
                                .pointer("/candidates/0/content/parts/0/text")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            return Response::new(Json(json!({ "text": text })));
                        }
                        return Response::new(Json(data));
                    }
                    let text = resp.text().await.unwrap_or_default();
                    return Response::new(text).with_header("content-type", "text/plain; charset=utf-8");
                }
                Ok(resp) => {
                    last_status = resp.status().as_u16();
                    let raw = resp.text().await.unwrap_or_default();
                    last_error = extract_upstream_err(&raw, last_status);
                }
                Err(err) => {
                    last_status = 502;
                    last_error = format!("STT request failed: {err}");
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

// ── Feature 6: SystemOne ────────────────────────────────────────────────────

pub async fn systemone(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(chat::error_json(400, "Missing required field: model"));
    };
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    if body.get("state").is_none() || body.get("state").is_some_and(Value::is_null) {
        return Ok(chat::error_json(400, "Missing required field: state"));
    }
    if !body.get("questions").is_some_and(Value::is_object) && !body.get("fields").is_some_and(Value::is_object) {
        return Ok(chat::error_json(400, "Missing required field: questions"));
    }
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_systemone(&model_str, &body, pinned.as_deref()).await)
}

fn build_systemone_url(override_url: Option<&str>, cfg: Option<&Value>) -> Option<String> {
    if let Some(ov) = override_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(path) = cfg.and_then(|c| c.get("path")).and_then(Value::as_str) {
            let host = ov.trim_end_matches('/');
            let p = path.trim_end_matches('/');
            if host.ends_with(p) {
                return Some(host.to_string());
            }
            if let Some((prefix, _)) = p.rsplit_once('/')
                && !prefix.is_empty()
                && host.ends_with(prefix)
            {
                return Some(format!("{host}{}", &p[prefix.len()..]));
            }
            return Some(format!("{host}{p}"));
        }
        return Some(ov.to_string());
    }
    cfg.and_then(|c| c.get("baseUrl"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

async fn dispatch_systemone(model_str: &str, body: &Value, pinned: Option<&str>) -> Response {
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }

    let mut last_error = String::from("All SystemOne attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "systemoneConfig"));
        let conns = resolve_connections(target, pinned, "systemoneConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let Some(mut url) = build_systemone_url(conn_base.as_deref(), cfg) else {
                last_error = format!("Provider '{}' does not support System One", target.provider_id);
                last_status = 400;
                continue;
            };
            if url.contains("{accountId}") {
                let account_id = rc
                    .connection
                    .as_ref()
                    .and_then(|c| c.get("providerSpecificData"))
                    .and_then(|d| d.get("accountId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if account_id.is_empty() {
                    last_error = format!(
                        "Provider '{}' requires accountId in providerSpecificData",
                        target.provider_id
                    );
                    last_status = 400;
                    continue;
                }
                url = url.replace("{accountId}", account_id);
            }
            if url.contains("{model}") {
                url = url.replace("{model}", &target.upstream_model);
            }

            let client = http_client(rc.proxy_url.as_deref(), 45);
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            if let Some(c) = cfg {
                apply_json_headers(&mut headers, c.get("headers"));
            }
            let auth_hdr = cfg.and_then(|c| c.get("authHeader")).and_then(Value::as_str);
            apply_auth_header(&mut headers, auth_hdr, rc.secret.as_deref());
            if target.provider_id == "opencode" || target.provider_id == "opencode-zen" {
                let sid = opencode::generate_session_id();
                if let Ok(hv) = HeaderValue::from_str(&sid) {
                    headers.insert("x-opencode-session", hv);
                }
            }

            let mut forward = body.clone();
            if let Some(map) = forward.as_object_mut() {
                map.insert("model".into(), json!(target.upstream_model));
                if cfg.and_then(|c| c.get("stateField")).and_then(Value::as_str) == Some("input")
                    && let Some(st) = map.remove("state")
                {
                    map.insert("input".into(), st);
                }
            }

            match client.post(&url).headers(headers).json(&forward).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let mut data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                    if data.pointer("/result/answers").is_some()
                        && data.get("answers").is_none()
                        && let Some(inner) = data.get("result").cloned()
                    {
                        data = inner;
                    }
                    return Response::new(Json(data));
                }
                Ok(resp) => {
                    last_status = resp.status().as_u16();
                    let raw = resp.text().await.unwrap_or_default();
                    last_error = extract_upstream_err(&raw, last_status);
                }
                Err(err) => {
                    last_status = 502;
                    last_error = format!("SystemOne request failed: {err}");
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

// ── Feature 7: Web Search & Web Fetch ───────────────────────────────────────

pub async fn search(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let query = body
        .get("query")
        .or_else(|| body.get("q"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if query.is_empty() {
        return Ok(chat::error_json(400, "Missing required field: query"));
    }
    let model_str = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("perplexity/sonar")
        .to_string();
    if let Err(resp) = authorize_and_check_model(&request, &model_str).await {
        return Ok(resp);
    }
    let pinned = chat::extract_pinned_connection_id(&request);
    Ok(dispatch_search(&model_str, &query, &body, pinned.as_deref()).await)
}

async fn dispatch_search(model_str: &str, query: &str, body: &Value, pinned: Option<&str>) -> Response {
    let started = Instant::now();
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Model not found: {model_str}"));
    }
    let max_results = body
        .get("max_results")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 50);

    let mut last_error = String::from("All search attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let search_cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "searchConfig"));
        let chat_cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "searchViaChat"));
        let cfg_key = if search_cfg.is_some() {
            "searchConfig"
        } else {
            "searchViaChat"
        };
        let conns = resolve_connections(target, pinned, cfg_key).await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }

        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let client = http_client(rc.proxy_url.as_deref(), 20);
            let mut headers = HeaderMap::new();
            let auth_hdr = search_cfg.and_then(|c| c.get("authHeader")).and_then(Value::as_str);

            if let Some(sc) = search_cfg {
                let base = conn_base
                    .as_deref()
                    .or_else(|| sc.get("baseUrl").and_then(Value::as_str))
                    .unwrap_or("");
                let method = sc.get("method").and_then(Value::as_str).unwrap_or("POST");
                apply_auth_header(&mut headers, auth_hdr, rc.secret.as_deref());

                let resp_res = match target.provider_id.as_str() {
                    "brave-search" => {
                        let q_enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
                        let ep = if body.get("search_type").and_then(Value::as_str) == Some("news") {
                            "news"
                        } else {
                            "web"
                        };
                        let u = format!(
                            "{}/{ep}/search?q={q_enc}&count={max_results}",
                            base.trim_end_matches('/')
                        );
                        client.get(&u).headers(headers).send().await
                    }
                    "searxng" => {
                        let q_enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
                        let u = format!("{base}?q={q_enc}&format=json");
                        client.get(&u).headers(headers).send().await
                    }
                    "serper" => {
                        let ep = if body.get("search_type").and_then(Value::as_str) == Some("news") {
                            "/news"
                        } else {
                            "/search"
                        };
                        headers.insert("content-type", HeaderValue::from_static("application/json"));
                        client
                            .post(format!("{}{ep}", base.trim_end_matches('/')))
                            .headers(headers)
                            .json(&json!({ "q": query, "num": max_results }))
                            .send()
                            .await
                    }
                    _ if method.eq_ignore_ascii_case("GET") => {
                        let q_enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
                        let u = format!("{base}?q={q_enc}&query={q_enc}&max_results={max_results}");
                        client.get(&u).headers(headers).send().await
                    }
                    _ => {
                        headers.insert("content-type", HeaderValue::from_static("application/json"));
                        client
                            .post(base)
                            .headers(headers)
                            .json(&json!({
                                "query": query,
                                "max_results": max_results,
                                "numResults": max_results,
                            }))
                            .send()
                            .await
                    }
                };

                match resp_res {
                    Ok(resp) if resp.status().is_success() => {
                        let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                        let results = normalize_search_results(&target.provider_id, &data);
                        return Response::new(Json(json!({
                            "provider": target.provider_id,
                            "query": query,
                            "results": results,
                            "total_results": results.len(),
                            "metrics": { "response_time_ms": started.elapsed().as_millis() as u64 },
                        })));
                    }
                    Ok(resp) => {
                        last_status = resp.status().as_u16();
                        let raw = resp.text().await.unwrap_or_default();
                        last_error = extract_upstream_err(&raw, last_status);
                    }
                    Err(err) => {
                        last_status = 502;
                        last_error = format!("Search request failed: {err}");
                    }
                }
            } else {
                let default_model = chat_cfg
                    .and_then(|c| c.get("defaultModel"))
                    .and_then(Value::as_str)
                    .unwrap_or("sonar");
                let use_model = if target.model_id.is_empty() {
                    default_model
                } else {
                    &target.upstream_model
                };
                let ep = conn_base
                    .as_deref()
                    .map(|b| join_endpoint(b, "/chat/completions"))
                    .or_else(|| {
                        chat_cfg
                            .and_then(|c| c.get("endpoint"))
                            .and_then(Value::as_str)
                            .map(|e| e.replace("{model}", use_model))
                    })
                    .unwrap_or_else(|| "https://api.perplexity.ai/chat/completions".to_string());
                headers.insert("content-type", HeaderValue::from_static("application/json"));
                let (hdr_name, payload) = if target.provider_id == "gemini" {
                    (
                        "x-goog-api-key",
                        json!({
                            "contents": [{ "role": "user", "parts": [{ "text": query }] }],
                            "tools": [{ "google_search": {} }],
                        }),
                    )
                } else {
                    (
                        "bearer",
                        json!({
                            "model": use_model,
                            "messages": [{ "role": "user", "content": query }],
                            "stream": false,
                        }),
                    )
                };
                apply_auth_header(&mut headers, Some(hdr_name), rc.secret.as_deref());
                match client.post(&ep).headers(headers).json(&payload).send().await {
                    Ok(resp) if resp.status().is_success() => {
                        let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                        let answer = data
                            .pointer("/choices/0/message/content")
                            .or_else(|| data.pointer("/candidates/0/content/parts/0/text"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let results = normalize_search_results(&target.provider_id, &data);
                        return Response::new(Json(json!({
                            "provider": target.provider_id,
                            "query": query,
                            "answer": answer,
                            "results": results,
                            "total_results": results.len(),
                            "metrics": { "response_time_ms": started.elapsed().as_millis() as u64 },
                        })));
                    }
                    Ok(resp) => {
                        last_status = resp.status().as_u16();
                        let raw = resp.text().await.unwrap_or_default();
                        last_error = extract_upstream_err(&raw, last_status);
                    }
                    Err(err) => {
                        last_status = 502;
                        last_error = format!("Search request failed: {err}");
                    }
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

fn normalize_search_results(provider: &str, data: &Value) -> Vec<Value> {
    let raw_items = data
        .get("results")
        .or_else(|| data.pointer("/web/results"))
        .or_else(|| data.get("organic"))
        .or_else(|| data.get("organic_results"))
        .or_else(|| data.get("news"))
        .or_else(|| data.get("items"))
        .or_else(|| data.get("data"))
        .and_then(Value::as_array);

    if let Some(items) = raw_items {
        return items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let url = item.get("url").or_else(|| item.get("link")).and_then(Value::as_str).unwrap_or("");
                let title = item.get("title").and_then(Value::as_str).unwrap_or("");
                let snippet = item
                    .get("content")
                    .or_else(|| item.get("snippet"))
                    .or_else(|| item.get("description"))
                    .or_else(|| item.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                json!({
                    "title": title,
                    "url": url,
                    "snippet": snippet,
                    "position": i + 1,
                    "score": item.get("score").cloned().unwrap_or(Value::Null),
                    "published_at": item.get("published_date").or_else(|| item.get("date")).cloned().unwrap_or(Value::Null),
                    "metadata": {},
                    "citation": { "provider": provider, "rank": i + 1 },
                })
            })
            .collect();
    }

    if let Some(chunks) = data
        .pointer("/candidates/0/groundingMetadata/groundingChunks")
        .and_then(Value::as_array)
    {
        return chunks
            .iter()
            .enumerate()
            .filter_map(|(i, ch)| {
                let w = ch.get("web")?;
                let url = w.get("uri").or_else(|| w.get("url")).and_then(Value::as_str)?;
                Some(json!({
                    "title": w.get("title").and_then(Value::as_str).unwrap_or(""),
                    "url": url,
                    "snippet": "",
                    "position": i + 1,
                    "citation": { "provider": provider, "rank": i + 1 },
                }))
            })
            .collect();
    }

    if let Some(citations) = data.get("citations").and_then(Value::as_array) {
        return citations
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let url = c.as_str()?;
                Some(json!({
                    "title": url,
                    "url": url,
                    "snippet": "",
                    "position": i + 1,
                    "citation": { "provider": provider, "rank": i + 1 },
                }))
            })
            .collect();
    }

    Vec::new()
}

pub async fn web_fetch(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(raw_url) = body.get("url").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
        return Ok(chat::error_json(400, "Missing required field: url"));
    };
    let (parsed_url, addrs) = match proxy::resolve_and_validate_public_url(raw_url).await {
        Ok(res) => res,
        Err(msg) => return Ok(chat::error_json(400, &msg)),
    };

    let format = body.get("format").and_then(Value::as_str).unwrap_or("markdown");
    let max_chars = body
        .get("max_characters")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0)
        .map(|n| n as usize);

    if let Some(model_str) = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let pinned = chat::extract_pinned_connection_id(&request);
        return Ok(dispatch_provider_fetch(model_str, parsed_url.as_str(), format, max_chars, pinned.as_deref()).await);
    }

    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(host) = parsed_url.host_str()
        && !addrs.is_empty()
    {
        let bare = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
        builder = builder.resolve_to_addrs(bare, &addrs);
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(err) => return Ok(chat::error_json(500, &format!("HTTP client error: {err}"))),
    };
    const MAX_FETCH_BYTES: usize = 2 * 1024 * 1024;
    match client.get(parsed_url.clone()).send().await {
        Ok(resp) if resp.status().is_success() => {
            let bytes = resp.bytes().await.unwrap_or_default();
            if bytes.len() > MAX_FETCH_BYTES {
                return Ok(chat::error_json(413, "Response exceeds 2 MB limit"));
            }
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            if let Some(limit) = max_chars {
                text = text.chars().take(limit).collect();
            }
            Ok(Response::new(Json(json!({
                "provider": "direct",
                "url": parsed_url.as_str(),
                "content": text,
                "fetchedAt": now_iso(),
            }))))
        }
        Ok(resp) => Ok(chat::error_json(502, &format!("Upstream returned {}", resp.status()))),
        Err(err) => Ok(chat::error_json(502, &format!("Fetch failed: {err}"))),
    }
}

async fn dispatch_provider_fetch(
    model_str: &str,
    target_url: &str,
    format: &str,
    max_chars: Option<usize>,
    pinned: Option<&str>,
) -> Response {
    let started = Instant::now();
    let targets = resolve_media_targets(model_str).await;
    if targets.is_empty() {
        return chat::error_json(400, &format!("Provider not found: {model_str}"));
    }
    let mut last_error = String::from("All fetch attempts failed");
    let mut last_status = 502u16;

    for target in &targets {
        let cfg = target
            .provider_entry
            .and_then(|e| providers::media_config(e, "fetchConfig"));
        let conns = resolve_connections(target, pinned, "fetchConfig").await;
        if conns.is_empty() {
            last_error = format!("No credentials for provider {}", target.provider_alias);
            last_status = 401;
            continue;
        }
        for rc in conns {
            let conn_base = target
                .node_base_url
                .clone()
                .or_else(|| connection_base_url(rc.connection.as_ref()));
            let base = conn_base
                .as_deref()
                .or_else(|| cfg.and_then(|c| c.get("baseUrl")).and_then(Value::as_str))
                .unwrap_or("");
            let client = http_client(rc.proxy_url.as_deref(), 30);
            let mut headers = HeaderMap::new();
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            let auth_hdr = cfg.and_then(|c| c.get("authHeader")).and_then(Value::as_str);
            apply_auth_header(&mut headers, auth_hdr, rc.secret.as_deref());

            let (req_url, payload) = match target.provider_id.as_str() {
                "firecrawl" => (base.to_string(), json!({ "url": target_url, "formats": [format] })),
                "tavily" => (base.to_string(), json!({ "urls": [target_url], "format": format })),
                "exa" => (base.to_string(), json!({ "ids": [target_url], "text": true })),
                "tinyfish" => (base.to_string(), json!({ "urls": [target_url], "format": format })),
                "ollama" => (base.to_string(), json!({ "url": target_url })),
                "jina-reader" => {
                    if let Ok(hv) = HeaderValue::from_str(format) {
                        headers.insert("x-respond-with", hv);
                    }
                    (base.to_string(), json!({ "url": target_url }))
                }
                _ => (base.to_string(), json!({ "url": target_url, "format": format })),
            };

            match client.post(&req_url).headers(headers).json(&payload).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let ctype = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let (title, mut text) = if ctype.contains("application/json") {
                        let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                        let t = data
                            .pointer("/data/metadata/title")
                            .or_else(|| data.pointer("/results/0/title"))
                            .or_else(|| data.get("title"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let content = data
                            .pointer(&format!("/data/{format}"))
                            .or_else(|| data.pointer("/data/markdown"))
                            .or_else(|| data.pointer("/data/content"))
                            .or_else(|| data.pointer("/results/0/raw_content"))
                            .or_else(|| data.pointer("/results/0/text"))
                            .or_else(|| data.get("content"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        (t, content)
                    } else {
                        (None, resp.text().await.unwrap_or_default())
                    };
                    if let Some(limit) = max_chars {
                        text = text.chars().take(limit).collect();
                    }
                    let length = text.len();
                    return Response::new(Json(json!({
                        "provider": target.provider_id,
                        "url": target_url,
                        "title": title,
                        "content": { "format": format, "text": text, "length": length },
                        "metadata": {},
                        "usage": {},
                        "metrics": { "response_time_ms": started.elapsed().as_millis() as u64 },
                    })));
                }
                Ok(resp) => {
                    last_status = resp.status().as_u16();
                    let raw = resp.text().await.unwrap_or_default();
                    last_error = extract_upstream_err(&raw, last_status);
                }
                Err(err) => {
                    last_status = 502;
                    last_error = format!("Fetch request failed: {err}");
                }
            }
        }
    }

    chat::error_json(last_status, &last_error)
}

// ── Media Model & Connection Probing ────────────────────────────────────────

pub fn infer_model_kind(provider: &str, model_id: &str) -> String {
    if let Some(entry) = providers::find(provider) {
        if let Some(m) = providers::find_model(entry, model_id)
            && let Some(k) = m.get("kind").or_else(|| m.get("type")).and_then(Value::as_str)
        {
            return k.to_string();
        }
        if let Some(first) = entry
            .get("serviceKinds")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
        {
            return first.to_string();
        }
    }
    "llm".to_string()
}

pub async fn probe_model(provider: &str, model_id: &str, kind: &str) -> Value {
    let started = Instant::now();
    let model_ref = if model_id.is_empty() {
        provider.to_string()
    } else {
        format!("{provider}/{model_id}")
    };

    let resp = match kind {
        "embedding" => dispatch_embeddings(&model_ref, &json!({ "model": model_ref, "input": "ping" }), None).await,
        "image" => {
            dispatch_images(
                &model_ref,
                &json!({ "model": model_ref, "prompt": "a white dot" }),
                false,
                None,
            )
            .await
        }
        "video" => {
            dispatch_videos(
                &model_ref,
                &json!({ "model": model_ref, "prompt": "a blue sky" }),
                "generations",
                None,
            )
            .await
        }
        "tts" => {
            dispatch_tts(
                &model_ref,
                "hi",
                &json!({ "model": model_ref, "input": "hi" }),
                false,
                None,
            )
            .await
        }
        "stt" => {
            let silent_wav = wrap_pcm_as_wav(&vec![0u8; 3200], 16000, 1, 16);
            dispatch_stt(
                &model_ref,
                silent_wav,
                "probe.wav",
                "audio/wav",
                None,
                None,
                None,
                None,
                None,
            )
            .await
        }
        "systemone" => {
            let body = json!({
                "model": model_ref,
                "state": "ping",
                "questions": { "ok": { "type": "noul", "instructions": "Is this a ping?" } }
            });
            dispatch_systemone(&model_ref, &body, None).await
        }
        "webSearch" => dispatch_search(&model_ref, "test", &json!({ "query": "test", "max_results": 1 }), None).await,
        "webFetch" => dispatch_provider_fetch(&model_ref, "https://example.com", "markdown", Some(200), None).await,
        _ => return json!({ "ok": false, "valid": false, "error": format!("Unsupported probe kind: {kind}") }),
    };

    let status = resp.status().as_u16();
    let ok = (200..300).contains(&status);
    let latency_ms = started.elapsed().as_millis() as u64;
    let err = if ok {
        Value::Null
    } else {
        json!(format!("Probe failed with HTTP {status}"))
    };
    json!({
        "ok": ok,
        "valid": ok,
        "kind": kind,
        "provider": provider,
        "model": model_id,
        "statusCode": status,
        "latencyMs": latency_ms,
        "probed": true,
        "error": err,
    })
}

pub async fn probe_connection_media(connection: &Value, model_override: Option<&str>) -> Value {
    let provider = connection.get("provider").and_then(Value::as_str).unwrap_or("");
    let conn_id = connection.get("id").and_then(Value::as_str).unwrap_or("");
    let kind = providers::find(provider)
        .and_then(|e| e.get("serviceKinds"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("embedding");
    let model_id = model_override
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            providers::find(provider)
                .and_then(|e| providers::models(e).first())
                .and_then(|m| m.get("id").and_then(Value::as_str))
                .map(str::to_string)
        })
        .unwrap_or_default();
    let mut result = probe_model(provider, &model_id, kind).await;
    if let Some(obj) = result.as_object_mut() {
        obj.insert("connectionId".into(), json!(conn_id));
    }
    let valid = result.get("valid").and_then(Value::as_bool).unwrap_or(false);
    if !conn_id.is_empty() {
        let now = now_iso();
        let patch = if valid {
            json!({ "testStatus": "active", "lastError": Value::Null, "lastErrorAt": Value::Null, "lastTestedAt": now })
        } else {
            json!({ "testStatus": "error", "lastError": result.get("error").cloned().unwrap_or(json!("Test failed")), "lastErrorAt": now, "lastTestedAt": now })
        };
        let _ = provider_store::update(conn_id, &patch).await;
    }
    result
}
