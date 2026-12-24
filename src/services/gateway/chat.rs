use std::sync::Arc;

use laravel::http::{Request, Response, Streamed};
use laravel::prelude::*;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::services::gateway::providers;
use crate::services::gateway::translator;
use crate::services::storage::{api_keys, combos, providers as provider_store, settings, usage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClientFormat {
    OpenAi,
    Claude,
    Responses,
    Gemini,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpstreamFormat {
    OpenAi,
    Claude,
    Gemini,
    Vertex,
    Ollama,
    Unsupported,
}

struct Target {
    provider_alias: String,
    provider_entry: Option<&'static Value>,
    model_id: String,
    /// Model id sent upstream (`upstreamModelId` when the registry declares one).
    upstream_model: String,
}

struct UpstreamAuth {
    headers: HeaderMap,
    url: String,
    format: UpstreamFormat,
    connection_id: Option<String>,
    proxy: Option<String>,
}

fn strip_marker(model: &str) -> &str {
    model.strip_suffix("[1m]").unwrap_or(model)
}

async fn resolve_candidates(model_str: &str) -> Vec<Target> {
    let model = strip_marker(model_str.trim());

    // Combo lookup first.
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
                    let mut resolved = resolve_single(&member);
                    targets.append(&mut resolved);
                }
            }
        }
        if !targets.is_empty() {
            return targets;
        }
    }

    // Model aliases from settings (`modelAliases: { alias: "provider/model" }`).
    if let Ok(settings_value) = settings::read().await
        && let Some(mapped) = settings_value
            .get("modelAliases")
            .and_then(|aliases| aliases.get(model))
            .and_then(Value::as_str)
    {
        let resolved = resolve_single(mapped);
        if !resolved.is_empty() {
            return resolved;
        }
    }

    resolve_single(model)
}

fn resolve_single(model: &str) -> Vec<Target> {
    if let Some((alias, rest)) = model.split_once('/') {
        if let Some(entry) = providers::find(alias) {
            return vec![Target {
                provider_alias: providers::alias_of(entry).to_string(),
                provider_entry: Some(entry),
                model_id: rest.to_string(),
                upstream_model: providers::upstream_model_id(entry, rest),
            }];
        }
        // Unknown provider prefix: may be a custom/compatible provider connection.
        return vec![Target {
            provider_alias: alias.to_string(),
            provider_entry: None,
            model_id: rest.to_string(),
            upstream_model: rest.to_string(),
        }];
    }

    // Bare model id: find a registry provider that lists it, else treat the prefix as
    // the provider alias when one exists with that id.
    for entry in providers::all() {
        let alias = providers::alias_of(entry);
        if providers::models(entry)
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(model))
        {
            return vec![Target {
                provider_alias: alias.to_string(),
                provider_entry: Some(entry),
                model_id: model.to_string(),
                upstream_model: providers::upstream_model_id(entry, model),
            }];
        }
    }
    Vec::new()
}

async fn find_connection(provider_alias: &str, provider_id: &str) -> Option<Value> {
    let mut connections = provider_store::list_by_provider(provider_id).await.ok()?;
    if connections.is_empty() && provider_alias != provider_id {
        connections = provider_store::list_by_provider(provider_alias).await.ok()?;
    }
    connections.into_iter().next()
}

fn env_api_key(provider_id: &str) -> Option<String> {
    let normalized = provider_id.to_ascii_uppercase().replace(['-', '.'], "_");
    for name in [
        format!("{normalized}_API_KEY"),
        format!("{}_API_KEY", normalized.replace('_', "")),
    ] {
        if let Ok(value) = std::env::var(&name)
            && !value.trim().is_empty()
        {
            return Some(value);
        }
    }
    match provider_id {
        "openai" => std::env::var("OPENAI_API_KEY").ok(),
        "claude" | "anthropic" => std::env::var("ANTHROPIC_API_KEY").ok(),
        "gemini" => std::env::var("GEMINI_API_KEY").ok(),
        "openrouter" => std::env::var("OPENROUTER_API_KEY").ok(),
        "deepseek" => std::env::var("DEEPSEEK_API_KEY").ok(),
        "groq" => std::env::var("GROQ_API_KEY").ok(),
        _ => None,
    }
}

fn connection_secret(connection: &Value) -> Option<String> {
    connection
        .get("apiKey")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            connection
                .get("accessToken")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
}

fn apply_auth(headers: &mut HeaderMap, entry: Option<&Value>, secret: &str, format: UpstreamFormat) {
    let transport = entry.and_then(|e| e.get("transport"));
    let auth = transport.and_then(|t| t.get("auth"));

    let mut applied = false;
    if let Some(auth) = auth {
        let (node, key_kind) = if auth.get("apiKey").is_some() {
            (auth.get("apiKey"), "apiKey")
        } else if auth.get("oauth").is_some() {
            (auth.get("oauth"), "oauth")
        } else {
            (Some(auth), "")
        };
        if let Some(node) = node {
            let header = node.get("header").and_then(Value::as_str);
            let scheme = node.get("scheme").and_then(Value::as_str);
            if let Some(header) = header {
                let value = match scheme {
                    Some("raw") | Some("") | None => secret.to_string(),
                    Some("bearer") => format!("Bearer {secret}"),
                    Some("x-api-key") => secret.to_string(),
                    Some(_) => format!("Bearer {secret}"),
                };
                if let (Ok(name), Ok(value)) =
                    (HeaderName::from_bytes(header.as_bytes()), HeaderValue::from_str(&value))
                {
                    headers.insert(name, value);
                    applied = true;
                }
            }
            let _ = key_kind;
        }
    }

    if !applied {
        let bearer = format!("Bearer {secret}");
        if let Ok(value) = HeaderValue::from_str(&bearer) {
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
    }

    if format == UpstreamFormat::Claude && !headers.contains_key("anthropic-version") {
        headers.insert(
            HeaderName::from_static("anthropic-version"),
            HeaderValue::from_static("2023-06-01"),
        );
    }
    if format == UpstreamFormat::Gemini {
        headers.remove(reqwest::header::AUTHORIZATION);
        if let Ok(value) = HeaderValue::from_str(secret) {
            headers.insert(HeaderName::from_static("x-goog-api-key"), value);
        }
    }
}

fn apply_registry_headers(headers: &mut HeaderMap, entry: &Value) {
    if let Some(map) = entry
        .get("transport")
        .and_then(|t| t.get("headers"))
        .and_then(Value::as_object)
    {
        for (name, value) in map {
            if let (Some(text), Ok(header_name), Ok(header_value)) = (
                value.as_str(),
                HeaderName::from_bytes(name.as_bytes()),
                value
                    .as_str()
                    .map(HeaderValue::from_str)
                    .unwrap_or(Ok(HeaderValue::from_static(""))),
            ) {
                headers.insert(header_name, header_value);
                let _ = text;
            }
        }
    }
}

fn format_from_entry(entry: &Value) -> UpstreamFormat {
    match providers::format(entry) {
        "claude" => UpstreamFormat::Claude,
        "gemini" => UpstreamFormat::Gemini,
        "vertex" => UpstreamFormat::Vertex,
        "ollama" => UpstreamFormat::Ollama,
        "kiro" | "cursor" | "antigravity" | "commandcode" | "deepseek-web" | "gemini-web" | "kimi-web"
        | "openai-responses" => UpstreamFormat::Unsupported,
        _ => UpstreamFormat::OpenAi,
    }
}

fn has_valid_openai_choices(value: &Value) -> bool {
    let Some(first) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    else {
        return false;
    };
    let Some(msg) = first.get("message") else {
        return false;
    };
    let has_content = msg
        .get("content")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let has_reasoning = msg
        .get("reasoning_content")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let has_tools = msg
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    has_content || has_reasoning || has_tools
}

fn normalize_base_url(base: &str, format: UpstreamFormat, model: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    match format {
        UpstreamFormat::OpenAi => {
            if trimmed.ends_with("/chat/completions")
                || trimmed.ends_with("/messages")
                || trimmed.ends_with("/responses")
            {
                trimmed.to_string()
            } else if trimmed.ends_with("/v1") || trimmed.contains("/v1/") {
                format!("{trimmed}/chat/completions")
            } else {
                format!("{trimmed}/v1/chat/completions")
            }
        }
        UpstreamFormat::Claude => {
            if trimmed.ends_with("/messages") {
                trimmed.to_string()
            } else if trimmed.ends_with("/v1") {
                format!("{trimmed}/messages")
            } else {
                format!("{trimmed}/v1/messages")
            }
        }
        UpstreamFormat::Gemini => {
            if trimmed.contains(":generateContent") || trimmed.contains(":streamGenerateContent") {
                trimmed.to_string()
            } else {
                format!("{trimmed}/{model}:generateContent")
            }
        }
        // Vertex's URL carries project/location and is assembled in `build_upstream`.
        UpstreamFormat::Vertex | UpstreamFormat::Unsupported => trimmed.to_string(),
        UpstreamFormat::Ollama => {
            if trimmed.ends_with("/api/chat") || trimmed.ends_with("/api/generate") {
                trimmed.to_string()
            } else {
                format!("{trimmed}/api/chat")
            }
        }
    }
}

/// Build the Vertex AI `generateContent` URL from the connection's project/location
/// (or `VERTEX_PROJECT_ID` / `VERTEX_LOCATION`, location defaulting to `global`).
fn vertex_url(base: &str, connection: Option<&Value>, model: &str) -> String {
    let data = connection.and_then(|c| c.get("providerSpecificData"));
    let project = data
        .and_then(|d| d.get("projectId"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| std::env::var("VERTEX_PROJECT_ID").ok())
        .unwrap_or_default();
    let location = data
        .and_then(|d| d.get("location"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| std::env::var("VERTEX_LOCATION").ok())
        .unwrap_or_else(|| "global".into());
    let trimmed = base.trim_end_matches('/');
    let host = if trimmed.is_empty() || trimmed == "https://aiplatform.googleapis.com" {
        if location == "global" {
            "https://aiplatform.googleapis.com".to_string()
        } else {
            format!("https://{location}-aiplatform.googleapis.com")
        }
    } else {
        trimmed.to_string()
    };
    format!("{host}/v1/projects/{project}/locations/{location}/publishers/google/models/{model}:generateContent")
}

/// Convert an Ollama `/api/chat` response into an OpenAI chat completion.
fn ollama_to_openai_response(body: &Value, model: &str) -> Value {
    let content = body
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let prompt = body.get("prompt_eval_count").and_then(Value::as_i64).unwrap_or(0);
    let completion = body.get("eval_count").and_then(Value::as_i64).unwrap_or(0);
    let done = body.get("done").and_then(Value::as_bool).unwrap_or(true);
    json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": if done { json!("stop") } else { Value::Null },
        }],
        "usage": {
            "prompt_tokens": prompt,
            "completion_tokens": completion,
            "total_tokens": prompt + completion,
        },
    })
}

fn transform_ollama_payload(
    ctx: &StreamContext,
    payload: &Value,
    state: &mut SseState,
    usage_prompt: &mut i64,
    usage_completion: &mut i64,
) -> Vec<String> {
    let content = payload
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let done = payload.get("done").and_then(Value::as_bool).unwrap_or(false);
    if let Some(prompt) = payload.get("prompt_eval_count").and_then(Value::as_i64) {
        *usage_prompt = prompt;
    }
    if let Some(completion) = payload.get("eval_count").and_then(Value::as_i64) {
        *usage_completion = completion;
    }
    if content.is_empty() && !done {
        return Vec::new();
    }
    let openai = json!({
        "choices": [{
            "index": 0,
            "delta": if content.is_empty() { json!({}) } else { json!({ "content": content }) },
            "finish_reason": if done { json!("stop") } else { Value::Null },
        }],
        "usage": {
            "prompt_tokens": *usage_prompt,
            "completion_tokens": *usage_completion,
        },
    });
    transform_openai_payload(ctx, &openai, state, usage_prompt, usage_completion)
}

fn oauth_env(provider_id: &str, suffix: &str) -> Option<String> {
    let normalized: String = provider_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    std::env::var(format!("{normalized}_OAUTH_{suffix}"))
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Refresh an OAuth provider connection when it is expired (or `force` is set on 401).
async fn refresh_oauth_connection(provider_id: &str, connection: &Value, force: bool) -> Option<Value> {
    if connection.get("authType").and_then(Value::as_str) != Some("oauth") {
        return None;
    }
    let refresh_token = connection.get("refreshToken").and_then(Value::as_str)?;
    if !force {
        let expires_at = connection
            .get("expiresAt")
            .and_then(Value::as_str)
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok());
        if let Some(expires) = expires_at
            && expires.with_timezone(&chrono::Utc) > chrono::Utc::now() + chrono::Duration::seconds(60)
        {
            return None;
        }
    }
    let token_url = oauth_env(provider_id, "TOKEN_URL")?;
    let client_id = oauth_env(provider_id, "CLIENT_ID")?;
    let client_secret = oauth_env(provider_id, "CLIENT_SECRET").unwrap_or_default();
    let response = reqwest::Client::new()
        .post(&token_url)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload.get("access_token").and_then(Value::as_str)?;
    let mut update = json!({ "accessToken": access_token });
    if let Some(map) = update.as_object_mut() {
        if let Some(new_refresh) = payload.get("refresh_token").cloned() {
            map.insert("refreshToken".into(), new_refresh);
        }
        if let Some(secs) = payload.get("expires_in").and_then(Value::as_i64) {
            map.insert(
                "expiresAt".into(),
                json!((chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()),
            );
        }
    }
    let connection_id = connection.get("id").and_then(Value::as_str)?;
    crate::services::storage::providers::update(connection_id, &update)
        .await
        .ok()
        .flatten()
}

async fn build_upstream(target: &Target, stream: bool) -> Option<UpstreamAuth> {
    let entry = target.provider_entry;
    let provider_id = entry
        .map(providers::id_of)
        .unwrap_or(target.provider_alias.as_str())
        .to_string();
    let mut connection = find_connection(&target.provider_alias, &provider_id).await;
    if let Some(current) = &connection
        && let Some(refreshed) = refresh_oauth_connection(&provider_id, current, false).await
    {
        connection = Some(refreshed);
    }
    let connection_id = connection
        .as_ref()
        .and_then(|c| c.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let secret = connection
        .as_ref()
        .and_then(connection_secret)
        .or_else(|| env_api_key(&provider_id))?;

    let format = entry.map(format_from_entry).unwrap_or(UpstreamFormat::OpenAi);
    let base_override = connection
        .as_ref()
        .and_then(|c| {
            c.get("baseUrl").and_then(Value::as_str).or_else(|| {
                c.get("providerSpecificData")
                    .and_then(|d| d.get("baseUrl"))
                    .and_then(Value::as_str)
            })
        })
        .map(str::to_string);
    let base = base_override
        .as_deref()
        .or_else(|| entry.and_then(providers::base_url))
        .unwrap_or("");

    let mut url = if format == UpstreamFormat::Vertex {
        vertex_url(base, connection.as_ref(), &target.upstream_model)
    } else {
        normalize_base_url(base, format, &target.upstream_model)
    };
    if (format == UpstreamFormat::Gemini || format == UpstreamFormat::Vertex) && stream {
        url = url.replace(":generateContent", ":streamGenerateContent");
        url.push_str(if url.contains('?') { "&alt=sse" } else { "?alt=sse" });
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Some(entry) = entry {
        apply_registry_headers(&mut headers, entry);
    }
    apply_auth(&mut headers, entry, &secret, format);

    let mut proxy = connection
        .as_ref()
        .and_then(|c| c.get("proxyUrl").and_then(Value::as_str))
        .or_else(|| {
            connection
                .as_ref()
                .and_then(|c| c.get("providerSpecificData"))
                .and_then(|d| d.get("proxyUrl"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    if proxy.is_none()
        && let Some(pool_id) = connection
            .as_ref()
            .and_then(|c| c.get("proxyPoolId"))
            .and_then(Value::as_str)
        && let Ok(Some(pool)) = crate::services::storage::proxy_pools::get(pool_id).await
    {
        proxy = pool
            .get("url")
            .or_else(|| pool.get("proxy"))
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    Some(UpstreamAuth {
        headers,
        url,
        format,
        connection_id,
        proxy,
    })
}

fn build_upstream_body(
    format: UpstreamFormat,
    client: ClientFormat,
    body: &Value,
    target: &Target,
    stream: bool,
) -> Value {
    let mut internal = match client {
        ClientFormat::OpenAi => body.clone(),
        ClientFormat::Claude => translator::claude_request_to_openai(body, &target.model_id),
        ClientFormat::Responses => translator::responses_request_to_openai(body, &target.model_id),
        ClientFormat::Gemini => translator::gemini_request_to_openai(body, &target.model_id),
    };
    if let Some(map) = internal.as_object_mut() {
        map.insert("model".into(), json!(target.upstream_model));
        if stream {
            map.insert("stream".into(), json!(true));
        }
        if stream && format == UpstreamFormat::OpenAi {
            map.entry("stream_options")
                .or_insert_with(|| json!({ "include_usage": true }));
        }
    }
    match format {
        UpstreamFormat::OpenAi | UpstreamFormat::Ollama | UpstreamFormat::Unsupported => {
            if let Some(map) = internal.as_object_mut()
                && target
                    .provider_entry
                    .and_then(|e| e.get("transport"))
                    .and_then(|t| t.get("quirks"))
                    .and_then(|q| q.get("dropClientMetadata"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            {
                map.remove("metadata");
                map.remove("user");
            }
            internal
        }
        UpstreamFormat::Claude => translator::openai_to_claude_request(&internal, &target.upstream_model),
        UpstreamFormat::Gemini | UpstreamFormat::Vertex => translator::openai_to_gemini_request(&internal),
    }
}

fn response_to_client(format: UpstreamFormat, client: ClientFormat, value: Value, model: &str) -> Value {
    let openai = match format {
        UpstreamFormat::OpenAi | UpstreamFormat::Unsupported => value,
        UpstreamFormat::Claude => translator::claude_to_openai_response(&value, model),
        UpstreamFormat::Gemini | UpstreamFormat::Vertex => translator::gemini_to_openai_response(&value, model),
        UpstreamFormat::Ollama => ollama_to_openai_response(&value, model),
    };
    match client {
        ClientFormat::OpenAi => openai,
        ClientFormat::Claude => translator::openai_response_to_claude(&openai, model),
        ClientFormat::Responses => translator::openai_response_to_responses(&openai, model),
        ClientFormat::Gemini => translator::openai_response_to_gemini(&openai, model),
    }
}

fn usage_from_openai(openai: &Value) -> (i64, i64) {
    let usage = openai.get("usage");
    let prompt = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let completion = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    (prompt, completion)
}

fn extract_api_key(request: &Request) -> Option<String> {
    if let Some(auth) = request.header("authorization")
        && let Some(token) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer "))
    {
        return Some(token.trim().to_string());
    }
    request.header("x-api-key").map(str::trim).map(str::to_string)
}

fn deny(status: u16, message: &str, code: &str) -> Response {
    Response::new(Json(json!({
        "error": { "message": message, "type": "invalid_request_error", "code": code }
    })))
    .with_status(status)
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    let value = value.to_ascii_lowercase();
    if pattern == "*" || pattern.is_empty() {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return value.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix('*') {
        return value.ends_with(suffix);
    }
    value == pattern || value.rsplit('/').next() == Some(pattern.as_str())
}

pub fn model_allowed(record: &Value, model: &str) -> bool {
    let raw = record.get("allowedModels").and_then(Value::as_str).unwrap_or("*");
    if raw.trim().is_empty() || raw.trim() == "*" {
        return true;
    }
    raw.split(',').any(|pattern| wildcard_match(pattern, model))
}

fn endpoint_allowed(record: &Value, path: &str) -> bool {
    let raw = record.get("allowedEndpoints").and_then(Value::as_str).unwrap_or("[]");
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return true;
    }
    let list: Vec<String> = match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .collect(),
        _ => trimmed
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
    };
    if list.is_empty() || list.iter().any(|item| item == "*") {
        return true;
    }
    let path_lower = path.to_ascii_lowercase();
    list.iter()
        .any(|item| path_lower.ends_with(item) || path_lower.contains(item.as_str()))
}

fn expiry_passed(record: &Value) -> bool {
    let Some(raw) = record.get("expiresAt").and_then(Value::as_str) else {
        return false;
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return false;
    }
    let parsed = chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .ok()
        .or_else(|| {
            raw.parse::<i64>().ok().map(|value| {
                let millis = if value > 100_000_000_000 { value } else { value * 1000 };
                chrono::DateTime::from_timestamp_millis(millis).unwrap_or_else(chrono::Utc::now)
            })
        });
    match parsed {
        Some(at) => at <= chrono::Utc::now(),
        None => false,
    }
}

fn client_ip(request: &Request) -> String {
    request
        .header("x-forwarded-for")
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| request.header("x-real-ip").map(str::trim))
        .unwrap_or("127.0.0.1")
        .to_string()
}

async fn authorize(request: &Request) -> Result<Option<Value>, Response> {
    let Some(key) = extract_api_key(request) else {
        return Ok(None);
    };
    match api_keys::find_by_key(&key).await {
        Ok(Some(record)) => {
            let active = record.get("isActive").and_then(Value::as_bool).unwrap_or(true);
            if !active {
                return Err(deny(401, "API key is inactive.", "invalid_api_key"));
            }
            if expiry_passed(&record) {
                return Err(deny(401, "API key has expired.", "invalid_api_key"));
            }
            let whitelist = record.get("ipWhitelist").and_then(Value::as_str).unwrap_or("").trim();
            if !whitelist.is_empty() {
                let ip = client_ip(request);
                let allowed = whitelist
                    .split([',', '\n'])
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .any(|entry| wildcard_match(entry, &ip));
                if !allowed {
                    return Err(deny(
                        403,
                        "IP address is not allowed for this API key.",
                        "ip_not_allowed",
                    ));
                }
            }
            if !endpoint_allowed(&record, request.path()) {
                return Err(deny(
                    403,
                    "Endpoint is not allowed for this API key.",
                    "endpoint_not_allowed",
                ));
            }
            let id = record.get("id").and_then(Value::as_str).unwrap_or("");
            let used_tokens = record.get("usedTokens").and_then(Value::as_i64).unwrap_or(0);
            let token_limit = record.get("tokenLimit").and_then(Value::as_i64).unwrap_or(0);
            if token_limit > 0 && used_tokens >= token_limit {
                return Err(deny(429, "API key token limit exceeded.", "token_limit_exceeded"));
            }
            let used_requests = record.get("usedRequests").and_then(Value::as_i64).unwrap_or(0);
            let request_limit = record.get("requestLimit").and_then(Value::as_i64).unwrap_or(0);
            if request_limit > 0 && used_requests >= request_limit {
                return Err(deny(429, "API key request limit exceeded.", "request_limit_exceeded"));
            }
            let daily_cost_limit = record.get("dailyCostLimit").and_then(Value::as_f64).unwrap_or(0.0);
            let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let cost_spent = if record.get("costDay").and_then(Value::as_str) == Some(today.as_str()) {
                record.get("costSpent").and_then(Value::as_f64).unwrap_or(0.0)
            } else {
                0.0
            };
            if daily_cost_limit > 0.0 && cost_spent >= daily_cost_limit {
                return Err(deny(
                    429,
                    "API key daily cost limit exceeded.",
                    "daily_cost_limit_exceeded",
                ));
            }
            let rpm_limit = record.get("rpmLimit").and_then(Value::as_i64).unwrap_or(0);
            let tpm_limit = record.get("tpmLimit").and_then(Value::as_i64).unwrap_or(0);
            if (rpm_limit > 0 || tpm_limit > 0) && !id.is_empty() {
                let (requests, tokens) = usage::window_usage(id, 60).await.unwrap_or((0, 0));
                if rpm_limit > 0 && requests >= rpm_limit {
                    return Err(deny(429, "API key rate limit (RPM) exceeded.", "rate_limit_exceeded"));
                }
                if tpm_limit > 0 && tokens >= tpm_limit {
                    return Err(deny(429, "API key rate limit (TPM) exceeded.", "rate_limit_exceeded"));
                }
            }
            Ok(Some(record))
        }
        Ok(None) => Err(deny(401, "Invalid or expired API key.", "invalid_api_key")),
        Err(_) => Ok(None),
    }
}

fn inject_system_prompt(body: &mut Value, client: ClientFormat, prompt: &str) {
    if prompt.trim().is_empty() {
        return;
    }
    let Some(map) = body.as_object_mut() else { return };
    match client {
        ClientFormat::OpenAi | ClientFormat::Gemini => {
            if let Some(messages) = map.get_mut("messages").and_then(Value::as_array_mut) {
                messages.insert(0, json!({ "role": "system", "content": prompt }));
            }
        }
        ClientFormat::Claude => {
            if let Some(system) = map.get_mut("system") {
                match system {
                    Value::String(existing) => *existing = format!("{prompt}\n\n{existing}"),
                    Value::Array(blocks) => blocks.insert(0, json!({ "type": "text", "text": prompt })),
                    _ => {}
                }
            } else {
                map.insert("system".into(), json!(prompt));
            }
        }
        ClientFormat::Responses => {
            if let Some(instructions) = map.get_mut("instructions") {
                match instructions {
                    Value::String(existing) => *existing = format!("{prompt}\n\n{existing}"),
                    _ => *instructions = json!(prompt),
                }
            } else {
                map.insert("instructions".into(), json!(prompt));
            }
        }
    }
}

const MAX_UPSTREAM_RETRIES: u8 = 1;

pub async fn handle(request: Request, client: ClientFormat) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    handle_value(request, client, body).await
}

pub async fn handle_value(request: Request, client: ClientFormat, mut body: Value) -> laravel::Result<Response> {
    let key_record = match authorize(&request).await {
        Ok(record) => record,
        Err(response) => return Ok(response),
    };

    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(error_response(client, 400, "Missing model"));
    };
    if let Some(record) = &key_record
        && !model_allowed(record, &model_str)
    {
        return Ok(error_response(client, 403, "Model is not allowed for this API key."));
    }
    if let Some(record) = &key_record {
        let prompt = record.get("systemPrompt").and_then(Value::as_str).unwrap_or("");
        inject_system_prompt(&mut body, client, prompt);
    }
    if let Ok(settings) = crate::services::storage::settings::read().await
        && settings.get("rtkEnabled").and_then(Value::as_bool).unwrap_or(false)
    {
        let max = settings
            .get("rtkMaxChars")
            .and_then(Value::as_u64)
            .unwrap_or(4000)
            .max(200) as usize;
        compress_tool_outputs(&mut body, max);
    }
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let endpoint = request.path().to_string();
    let started = std::time::Instant::now();

    let targets = resolve_candidates(&model_str).await;
    if targets.is_empty() {
        return Ok(error_response(client, 400, &format!("Model not found: {model_str}")));
    }

    let mut last_error: Option<String> = None;
    let total_targets = targets.len();
    for (target_idx, target) in targets.into_iter().enumerate() {
        let has_more_targets = target_idx + 1 < total_targets;
        if target.provider_entry.map(format_from_entry) == Some(UpstreamFormat::Unsupported) {
            let reason = format!(
                "Skipping unsupported upstream format for {}/{}",
                target.provider_alias, target.model_id
            );
            crate::services::console_log::push(format!("[WARN] {reason}"));
            last_error = Some(reason);
            continue;
        }
        let Some(mut upstream) = build_upstream(&target, stream).await else {
            last_error = Some(format!("No credentials for provider {}", target.provider_alias));
            continue;
        };
        let mut upstream_body = build_upstream_body(upstream.format, client, &body, &target, stream);
        let client_http = match upstream.proxy.as_deref().and_then(|url| reqwest::Proxy::all(url).ok()) {
            Some(proxy) => reqwest::Client::builder().proxy(proxy).build().unwrap_or_default(),
            None => reqwest::Client::new(),
        };
        let mut attempt = 0u8;
        let response = loop {
            let request_builder = client_http
                .post(&upstream.url)
                .headers(upstream.headers.clone())
                .json(&upstream_body);
            match request_builder.send().await {
                Ok(response) => {
                    let status = response.status();
                    if status.as_u16() == 401 && attempt < MAX_UPSTREAM_RETRIES {
                        let provider_id = target
                            .provider_entry
                            .map(providers::id_of)
                            .unwrap_or(target.provider_alias.as_str())
                            .to_string();
                        if let Some(connection) = find_connection(&target.provider_alias, &provider_id).await
                            && let Some(refreshed) = refresh_oauth_connection(&provider_id, &connection, true).await
                            && let Some(rebuilt) = build_upstream(&target, stream).await
                        {
                            upstream = rebuilt;
                            upstream_body = build_upstream_body(upstream.format, client, &body, &target, stream);
                            let _ = refreshed;
                            attempt += 1;
                            continue;
                        }
                    }
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    if retryable && attempt < MAX_UPSTREAM_RETRIES {
                        attempt += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(200 * attempt as u64)).await;
                        continue;
                    }
                    break Some(response);
                }
                Err(error) => {
                    if attempt < MAX_UPSTREAM_RETRIES {
                        attempt += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(200 * attempt as u64)).await;
                        continue;
                    }
                    last_error = Some(format!("Upstream request failed: {error}"));
                    break None;
                }
            }
        };
        let Some(response) = response else {
            continue;
        };
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            crate::services::console_log::push(format!(
                "[WARN] ✗ {status} {}/{}",
                target.provider_alias, target.model_id
            ));
            if status.is_client_error() && status.as_u16() != 429 && !has_more_targets {
                return Ok(error_response(client, status.as_u16(), &text));
            }
            last_error = Some(format!("Upstream returned {status}: {text}"));
            continue;
        }

        let model_name = format!("{}/{}", target.provider_alias, target.model_id);
        let api_key_id = key_record
            .as_ref()
            .and_then(|k| k.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string);

        if stream {
            let transform = StreamContext {
                upstream: upstream.format,
                client,
                model: model_name.clone(),
                provider: target.provider_alias.clone(),
                connection_id: upstream.connection_id.clone(),
                api_key_id: api_key_id.clone(),
                endpoint: endpoint.clone(),
                started,
            };
            let bytes_stream = response.bytes_stream();
            let streamed = Streamed::channel(move |sender| async move {
                use futures::StreamExt;
                let mut state = SseState::new();
                let mut upstream_stream = bytes_stream;
                let mut buffer = String::new();
                let mut usage_prompt = 0i64;
                let mut usage_completion = 0i64;
                while let Some(chunk) = upstream_stream.next().await {
                    let Ok(chunk) = chunk else { break };
                    buffer.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(index) = buffer.find('\n') {
                        let line = buffer[..index].trim_end_matches('\r').to_string();
                        buffer.drain(..=index);
                        let out =
                            transform_line(&transform, &line, &mut state, &mut usage_prompt, &mut usage_completion);
                        for frame in out {
                            sender.send(frame).await?;
                        }
                    }
                }
                if !buffer.is_empty() {
                    let line = buffer.trim_end_matches('\r').to_string();
                    let out = transform_line(&transform, &line, &mut state, &mut usage_prompt, &mut usage_completion);
                    for frame in out {
                        sender.send(frame).await?;
                    }
                }
                let tail = finish_stream(&transform, &mut state, usage_prompt, usage_completion);
                for frame in tail {
                    sender.send(frame).await?;
                }
                let latency_ms = transform.started.elapsed().as_millis() as i64;
                crate::services::console_log::push(format!(
                    "[INFO] ✓ DONE {latency_ms}ms · {}/{} · IN {usage_prompt} · OUT {usage_completion}",
                    transform.provider, transform.model
                ));
                let _ = usage::record(&usage::UsageEntry {
                    provider: &transform.provider,
                    model: &transform.model,
                    connection_id: transform.connection_id.as_deref(),
                    api_key: transform.api_key_id.as_deref(),
                    endpoint: &transform.endpoint,
                    prompt_tokens: usage_prompt,
                    completion_tokens: usage_completion,
                    cost: 0.0,
                    status: "success",
                    request_id: &state.request_id,
                    latency_ms: Some(latency_ms),
                    ttft_ms: state.ttft_ms,
                    cached: false,
                    meta: None,
                })
                .await;
                if let Some(key_id) = &transform.api_key_id {
                    let _ = api_keys::add_usage(key_id, usage_prompt + usage_completion, 1).await;
                }
                Ok(())
            });
            return Ok(Response::new(
                streamed
                    .content_type("text/event-stream")
                    .with_header("cache-control", "no-cache")
                    .with_header("connection", "keep-alive")
                    .with_header("x-accel-buffering", "no"),
            ));
        }

        let raw_bytes = response.bytes().await.unwrap_or_default();
        let Ok(upstream_json) = serde_json::from_slice::<Value>(&raw_bytes) else {
            let msg = format!(
                "Upstream returned non-JSON body for {}/{}",
                target.provider_alias, target.model_id
            );
            crate::services::console_log::push(format!("[WARN] {msg}"));
            last_error = Some(msg);
            continue;
        };
        if upstream_json.get("error").is_some() {
            let msg = format!(
                "Upstream returned error payload for {}/{}",
                target.provider_alias, target.model_id
            );
            crate::services::console_log::push(format!("[WARN] {msg}"));
            last_error = Some(msg);
            continue;
        }
        let openai_equivalent = match upstream.format {
            UpstreamFormat::OpenAi | UpstreamFormat::Unsupported => upstream_json.clone(),
            UpstreamFormat::Claude => translator::claude_to_openai_response(&upstream_json, &model_name),
            UpstreamFormat::Gemini | UpstreamFormat::Vertex => {
                translator::gemini_to_openai_response(&upstream_json, &model_name)
            }
            UpstreamFormat::Ollama => ollama_to_openai_response(&upstream_json, &model_name),
        };
        if !has_valid_openai_choices(&openai_equivalent) {
            let msg = format!(
                "Upstream returned no choices for {}/{}",
                target.provider_alias, target.model_id
            );
            crate::services::console_log::push(format!("[WARN] {msg}"));
            last_error = Some(msg);
            continue;
        }
        let (prompt_tokens, completion_tokens) = usage_from_openai(&openai_equivalent);
        let request_id = uuid::Uuid::new_v4().to_string();
        let latency_ms = started.elapsed().as_millis() as i64;
        crate::services::console_log::push(format!(
            "[INFO] ✓ DONE {latency_ms}ms · {}/{model_name} · IN {prompt_tokens} · OUT {completion_tokens}",
            target.provider_alias
        ));
        let _ = usage::record(&usage::UsageEntry {
            provider: &target.provider_alias,
            model: &model_name,
            connection_id: upstream.connection_id.as_deref(),
            api_key: api_key_id.as_deref(),
            endpoint: &endpoint,
            prompt_tokens,
            completion_tokens,
            cost: 0.0,
            status: "success",
            request_id: &request_id,
            latency_ms: Some(latency_ms),
            ttft_ms: None,
            cached: false,
            meta: None,
        })
        .await;
        let _ = crate::services::storage::observability::insert_request_detail(&json!({
            "id": request_id,
            "provider": target.provider_alias,
            "model": model_name,
            "connectionId": upstream.connection_id,
            "status": "success",
            "endpoint": endpoint,
            "client": match client { ClientFormat::OpenAi => "openai", ClientFormat::Claude => "claude", ClientFormat::Responses => "responses", ClientFormat::Gemini => "gemini" },
            "promptTokens": prompt_tokens,
            "completionTokens": completion_tokens,
            "latencyMs": started.elapsed().as_millis() as i64,
            "request": body,
            "response": openai_equivalent,
        }))
        .await;
        if let Some(key_id) = &api_key_id {
            let _ = api_keys::add_usage(key_id, prompt_tokens + completion_tokens, 1).await;
            let _ = api_keys::add_cost(key_id, 0.0).await;
        }

        let client_json = response_to_client(upstream.format, client, upstream_json, &model_name);
        return Ok(Response::new(Json(client_json)));
    }

    Ok(error_response(
        client,
        502,
        &last_error.unwrap_or_else(|| "All upstream attempts failed".to_string()),
    ))
}

fn error_response(client: ClientFormat, status: u16, message: &str) -> Response {
    let body = match client {
        ClientFormat::Claude => json!({
            "type": "error",
            "error": { "type": "api_error", "message": message },
        }),
        ClientFormat::Responses => json!({
            "error": { "message": message, "type": "server_error" },
        }),
        ClientFormat::OpenAi => json!({
            "error": { "message": message, "type": "invalid_request_error" },
        }),
        ClientFormat::Gemini => json!({
            "error": { "code": status, "message": message, "status": "INVALID_ARGUMENT" },
        }),
    };
    Response::new(Json(body)).with_status(status)
}

struct StreamContext {
    upstream: UpstreamFormat,
    client: ClientFormat,
    model: String,
    provider: String,
    connection_id: Option<String>,
    api_key_id: Option<String>,
    endpoint: String,
    started: std::time::Instant,
}

struct SseState {
    id: String,
    created: i64,
    claude_started: bool,
    claude_block_started: bool,
    claude_block_index: usize,
    responses_started: bool,
    finished: bool,
    request_id: String,
    ttft_ms: Option<i64>,
    saw_text: bool,
}

impl SseState {
    fn new() -> Self {
        Self {
            id: format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
            created: chrono::Utc::now().timestamp(),
            claude_started: false,
            claude_block_started: false,
            claude_block_index: 0,
            responses_started: false,
            finished: false,
            request_id: uuid::Uuid::new_v4().to_string(),
            ttft_ms: None,
            saw_text: false,
        }
    }
}

fn openai_chunk(state: &SseState, model: &str, delta: Value, finish: Option<&str>) -> String {
    let payload = json!({
        "id": state.id,
        "object": "chat.completion.chunk",
        "created": state.created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish,
        }],
    });
    format!("data: {payload}\n\n")
}

fn claude_event(event: &str, payload: Value) -> String {
    format!("event: {event}\ndata: {payload}\n\n")
}

fn transform_line(
    ctx: &StreamContext,
    line: &str,
    state: &mut SseState,
    usage_prompt: &mut i64,
    usage_completion: &mut i64,
) -> Vec<String> {
    if line.is_empty() {
        return Vec::new();
    }
    // Ollama streams NDJSON (one JSON object per line, no `data:` prefix).
    if ctx.upstream == UpstreamFormat::Ollama {
        return match serde_json::from_str::<Value>(line) {
            Ok(payload) => transform_ollama_payload(ctx, &payload, state, usage_prompt, usage_completion),
            Err(_) => Vec::new(),
        };
    }
    if let Some(rest) = line.strip_prefix("data:") {
        let data = rest.trim();
        if data == "[DONE]" {
            return finish_stream(ctx, state, *usage_prompt, *usage_completion);
        }
        let Ok(payload) = serde_json::from_str::<Value>(data) else {
            return Vec::new();
        };
        return match ctx.upstream {
            UpstreamFormat::OpenAi => transform_openai_payload(ctx, &payload, state, usage_prompt, usage_completion),
            UpstreamFormat::Claude => transform_claude_payload(ctx, &payload, state, usage_prompt, usage_completion),
            UpstreamFormat::Gemini | UpstreamFormat::Vertex | UpstreamFormat::Unsupported => {
                transform_gemini_payload(ctx, &payload, state, usage_prompt, usage_completion)
            }
            UpstreamFormat::Ollama => transform_openai_payload(ctx, &payload, state, usage_prompt, usage_completion),
        };
    }
    if ctx.upstream == ctx_client_format(ctx) && !line.starts_with("event:") && !line.starts_with(':') {
        // Unknown non-data line; pass through for same-format streams.
        return vec![format!("{line}\n")];
    }
    Vec::new()
}

fn ctx_client_format(ctx: &StreamContext) -> UpstreamFormat {
    match ctx.client {
        ClientFormat::OpenAi => UpstreamFormat::OpenAi,
        ClientFormat::Claude => UpstreamFormat::Claude,
        ClientFormat::Responses => UpstreamFormat::OpenAi,
        ClientFormat::Gemini => UpstreamFormat::OpenAi,
    }
}

fn gemini_chunk(model: &str, text: &str, finish: Option<&str>) -> String {
    let mut candidate = json!({
        "content": { "role": "model", "parts": if text.is_empty() { json!([]) } else { json!([{ "text": text }]) } },
        "index": 0,
    });
    if let Some(reason) = finish {
        candidate["finishReason"] = json!(reason);
    }
    let payload = json!({ "candidates": [candidate], "modelVersion": model });
    format!("data: {payload}\n\n")
}

fn transform_openai_payload(
    ctx: &StreamContext,
    payload: &Value,
    state: &mut SseState,
    usage_prompt: &mut i64,
    usage_completion: &mut i64,
) -> Vec<String> {
    if let Some(usage) = payload.get("usage") {
        if let Some(prompt) = usage.get("prompt_tokens").and_then(Value::as_i64) {
            *usage_prompt = prompt;
        }
        if let Some(completion) = usage.get("completion_tokens").and_then(Value::as_i64) {
            *usage_completion = completion;
        }
    }
    let delta = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|c| c.get("delta"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let finish = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .map(str::to_string);

    if ctx.client == ClientFormat::Gemini {
        let text = delta.get("content").and_then(Value::as_str).unwrap_or("");
        let mapped = finish.as_deref().map(|r| match r {
            "length" => "MAX_TOKENS",
            "content_filter" => "SAFETY",
            _ => "STOP",
        });
        if text.is_empty() && mapped.is_none() {
            return Vec::new();
        }
        return vec![gemini_chunk(&ctx.model, text, mapped)];
    }
    match ctx.client {
        ClientFormat::Gemini => unreachable!(),
        ClientFormat::OpenAi => {
            let mut out = Vec::new();
            let cleaned = json!({
                "id": state.id,
                "object": "chat.completion.chunk",
                "created": state.created,
                "model": ctx.model,
                "choices": [{
                    "index": 0,
                    "delta": delta,
                    "finish_reason": finish,
                }],
                "usage": payload.get("usage"),
            });
            out.push(format!("data: {cleaned}\n\n"));
            out
        }
        ClientFormat::Claude => {
            let mut out = Vec::new();
            if !state.claude_started {
                state.claude_started = true;
                out.push(claude_event(
                    "message_start",
                    json!({
                        "type": "message_start",
                        "message": {
                            "id": state.id,
                            "type": "message",
                            "role": "assistant",
                            "model": ctx.model,
                            "content": [],
                            "stop_reason": null,
                            "stop_sequence": null,
                            "usage": { "input_tokens": *usage_prompt, "output_tokens": 0 },
                        },
                    }),
                ));
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str) {
                if !state.claude_block_started {
                    state.claude_block_started = true;
                    state.claude_block_index = 0;
                    if state.ttft_ms.is_none() {
                        state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                    }
                    out.push(claude_event(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": 0,
                            "content_block": { "type": "text", "text": "" },
                        }),
                    ));
                }
                if !text.is_empty() {
                    state.saw_text = true;
                    out.push(claude_event(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": 0,
                            "delta": { "type": "text_delta", "text": text },
                        }),
                    ));
                }
            }
            if finish.is_some() {
                state.finished = true;
                if state.claude_block_started {
                    out.push(claude_event(
                        "content_block_stop",
                        json!({ "type": "content_block_stop", "index": 0 }),
                    ));
                }
                let stop_reason = match finish.as_deref() {
                    Some("length") => "max_tokens",
                    Some("tool_calls") => "tool_use",
                    _ => "end_turn",
                };
                out.push(claude_event(
                    "message_delta",
                    json!({
                        "type": "message_delta",
                        "delta": { "stop_reason": stop_reason, "stop_sequence": null },
                        "usage": { "output_tokens": *usage_completion },
                    }),
                ));
                out.push(claude_event("message_stop", json!({ "type": "message_stop" })));
            }
            out
        }
        ClientFormat::Responses => {
            let mut out = Vec::new();
            if !state.responses_started {
                state.responses_started = true;
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.created",
                        "response": {
                            "id": state.id, "object": "response", "status": "in_progress",
                            "model": ctx.model, "output": [],
                        }
                    })
                ));
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.output_item.added",
                        "output_index": 0,
                        "item": {
                            "type": "message", "id": format!("msg_{}", state.id),
                            "status": "in_progress", "role": "assistant", "content": [],
                        }
                    })
                ));
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str)
                && !text.is_empty()
            {
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.output_text.delta",
                        "item_id": format!("msg_{}", state.id),
                        "output_index": 0,
                        "content_index": 0,
                        "delta": text,
                    })
                ));
            }
            if finish.is_some() {
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.completed",
                        "response": {
                            "id": state.id, "object": "response", "status": "completed",
                            "model": ctx.model,
                            "usage": {
                                "input_tokens": *usage_prompt,
                                "output_tokens": *usage_completion,
                                "total_tokens": *usage_prompt + *usage_completion,
                            },
                        }
                    })
                ));
            }
            out
        }
    }
}

fn transform_claude_payload(
    ctx: &StreamContext,
    payload: &Value,
    state: &mut SseState,
    usage_prompt: &mut i64,
    usage_completion: &mut i64,
) -> Vec<String> {
    let event_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    if ctx.client == ClientFormat::Gemini {
        return match event_type {
            "content_block_delta" => {
                let delta = payload.get("delta").cloned().unwrap_or_else(|| json!({}));
                let text = delta.get("text").and_then(Value::as_str).unwrap_or("");
                if text.is_empty() {
                    Vec::new()
                } else {
                    vec![gemini_chunk(&ctx.model, text, None)]
                }
            }
            "message_delta" => {
                let stop_reason = payload
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str);
                let mapped = match stop_reason {
                    Some("max_tokens") => "MAX_TOKENS",
                    _ => "STOP",
                };
                vec![gemini_chunk(&ctx.model, "", Some(mapped))]
            }
            "message_stop" => {
                state.finished = true;
                Vec::new()
            }
            "error" => vec![format!("data: {payload}\n\n")],
            _ => Vec::new(),
        };
    }
    match event_type {
        "message_start" => {
            if let Some(usage) = payload.get("message").and_then(|m| m.get("usage"))
                && let Some(input) = usage.get("input_tokens").and_then(Value::as_i64)
            {
                *usage_prompt = input;
            }
            if ctx.client == ClientFormat::OpenAi {
                return vec![openai_chunk(
                    state,
                    &ctx.model,
                    json!({ "role": "assistant", "content": "" }),
                    None,
                )];
            }
            if ctx.client == ClientFormat::Claude {
                return vec![claude_event("message_start", payload.clone())];
            }
            Vec::new()
        }
        "content_block_delta" => {
            let delta = payload.get("delta").cloned().unwrap_or_else(|| json!({}));
            match delta.get("type").and_then(Value::as_str) {
                Some("text_delta") => {
                    let text = delta.get("text").and_then(Value::as_str).unwrap_or("");
                    if state.ttft_ms.is_none() {
                        state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                    }
                    match ctx.client {
                        ClientFormat::OpenAi => {
                            return vec![openai_chunk(state, &ctx.model, json!({ "content": text }), None)];
                        }
                        ClientFormat::Claude => return vec![claude_event("content_block_delta", payload.clone())],
                        ClientFormat::Responses => {
                            return vec![format!(
                                "data: {}\n\n",
                                json!({
                                    "type": "response.output_text.delta",
                                    "item_id": format!("msg_{}", state.id),
                                    "output_index": 0,
                                    "content_index": 0,
                                    "delta": text,
                                })
                            )];
                        }
                        ClientFormat::Gemini => unreachable!(),
                    }
                }
                _ => {
                    if ctx.client == ClientFormat::Claude {
                        return vec![claude_event("content_block_delta", payload.clone())];
                    }
                }
            }
            Vec::new()
        }
        "content_block_start" | "content_block_stop" | "ping" => {
            if ctx.client == ClientFormat::Claude {
                return vec![claude_event(event_type, payload.clone())];
            }
            Vec::new()
        }
        "message_delta" => {
            if let Some(usage) = payload.get("usage")
                && let Some(output) = usage.get("output_tokens").and_then(Value::as_i64)
            {
                *usage_completion = output;
            }
            match ctx.client {
                ClientFormat::Claude => return vec![claude_event("message_delta", payload.clone())],
                ClientFormat::OpenAi => {
                    let stop_reason = payload
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(Value::as_str);
                    let finish = match stop_reason {
                        Some("max_tokens") => Some("length"),
                        Some("tool_use") => Some("tool_calls"),
                        _ => Some("stop"),
                    };
                    state.finished = true;
                    return vec![openai_chunk(state, &ctx.model, json!({}), finish)];
                }
                ClientFormat::Responses => {}
                ClientFormat::Gemini => unreachable!(),
            }
            Vec::new()
        }
        "message_stop" => {
            if ctx.client == ClientFormat::Claude {
                return vec![claude_event("message_stop", payload.clone())];
            }
            if ctx.client == ClientFormat::OpenAi {
                state.finished = true;
                return vec!["data: [DONE]\n\n".to_string()];
            }
            Vec::new()
        }
        "error" => vec![format!("data: {}\n\n", payload)],
        _ => {
            if ctx.client == ClientFormat::Claude {
                vec![claude_event(event_type, payload.clone())]
            } else {
                Vec::new()
            }
        }
    }
}

fn transform_gemini_payload(
    ctx: &StreamContext,
    payload: &Value,
    state: &mut SseState,
    usage_prompt: &mut i64,
    usage_completion: &mut i64,
) -> Vec<String> {
    if let Some(usage) = payload.get("usageMetadata") {
        if let Some(prompt) = usage.get("promptTokenCount").and_then(Value::as_i64) {
            *usage_prompt = prompt;
        }
        if let Some(completion) = usage.get("candidatesTokenCount").and_then(Value::as_i64) {
            *usage_completion = completion;
        }
    }
    let candidate = payload
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let text: String = candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let finish = candidate.get("finishReason").and_then(Value::as_str);

    let mut out = Vec::new();
    if !text.is_empty() {
        if state.ttft_ms.is_none() {
            state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
        }
        match ctx.client {
            ClientFormat::OpenAi => out.push(openai_chunk(
                state,
                &ctx.model,
                json!({ "role": "assistant", "content": text }),
                None,
            )),
            ClientFormat::Claude => {
                if !state.claude_started {
                    state.claude_started = true;
                    out.push(claude_event(
                        "message_start",
                        json!({
                            "type": "message_start",
                            "message": {
                                "id": state.id, "type": "message", "role": "assistant",
                                "model": ctx.model, "content": [], "stop_reason": null,
                                "stop_sequence": null,
                                "usage": { "input_tokens": *usage_prompt, "output_tokens": 0 },
                            },
                        }),
                    ));
                    out.push(claude_event(
                        "content_block_start",
                        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
                    ));
                    state.claude_block_started = true;
                }
                out.push(claude_event(
                    "content_block_delta",
                    json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": text } }),
                ));
            }
            ClientFormat::Responses => {
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.output_text.delta",
                        "item_id": format!("msg_{}", state.id),
                        "output_index": 0, "content_index": 0, "delta": text,
                    })
                ));
            }
            ClientFormat::Gemini => out.push(gemini_chunk(&ctx.model, &text, None)),
        }
    }
    if let Some(reason) = finish {
        let mapped = match reason {
            "MAX_TOKENS" => "length",
            _ => "stop",
        };
        match ctx.client {
            ClientFormat::OpenAi => {
                state.finished = true;
                out.push(openai_chunk(state, &ctx.model, json!({}), Some(mapped)));
            }
            ClientFormat::Claude => {
                if state.claude_block_started {
                    out.push(claude_event(
                        "content_block_stop",
                        json!({ "type": "content_block_stop", "index": 0 }),
                    ));
                }
                out.push(claude_event(
                    "message_delta",
                    json!({
                        "type": "message_delta",
                        "delta": { "stop_reason": if mapped == "length" { "max_tokens" } else { "end_turn" }, "stop_sequence": null },
                        "usage": { "output_tokens": *usage_completion },
                    }),
                ));
                out.push(claude_event("message_stop", json!({ "type": "message_stop" })));
            }
            ClientFormat::Responses => {
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.completed",
                        "response": {
                            "id": state.id, "object": "response", "status": "completed",
                            "model": ctx.model,
                            "usage": {
                                "input_tokens": *usage_prompt,
                                "output_tokens": *usage_completion,
                                "total_tokens": *usage_prompt + *usage_completion,
                            },
                        }
                    })
                ));
            }
            ClientFormat::Gemini => {
                state.finished = true;
                out.push(gemini_chunk(
                    &ctx.model,
                    "",
                    Some(if mapped == "length" { "MAX_TOKENS" } else { "STOP" }),
                ));
            }
        }
    }
    out
}

fn finish_stream(ctx: &StreamContext, state: &mut SseState, _usage_prompt: i64, _usage_completion: i64) -> Vec<String> {
    if state.finished {
        return Vec::new();
    }
    state.finished = true;
    match ctx.client {
        ClientFormat::OpenAi => vec!["data: [DONE]\n\n".to_string()],
        ClientFormat::Claude => {
            let mut out = Vec::new();
            if !state.claude_started {
                out.push(claude_event(
                    "message_start",
                    json!({
                        "type": "message_start",
                        "message": {
                            "id": state.id, "type": "message", "role": "assistant",
                            "model": ctx.model, "content": [], "stop_reason": null,
                            "stop_sequence": null,
                            "usage": { "input_tokens": 0, "output_tokens": 0 },
                        },
                    }),
                ));
            }
            if state.claude_block_started {
                out.push(claude_event(
                    "content_block_stop",
                    json!({ "type": "content_block_stop", "index": 0 }),
                ));
            }
            out.push(claude_event(
                "message_delta",
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                    "usage": { "output_tokens": 0 },
                }),
            ));
            out.push(claude_event("message_stop", json!({ "type": "message_stop" })));
            out
        }
        ClientFormat::Responses => vec![format!(
            "data: {}\n\n",
            json!({
                "type": "response.completed",
                "response": {
                    "id": state.id, "object": "response", "status": "completed",
                    "model": ctx.model,
                    "usage": { "input_tokens": 0, "output_tokens": 0, "total_tokens": 0 },
                }
            })
        )],
        ClientFormat::Gemini => Vec::new(),
    }
}

pub fn shared_client() -> Arc<reqwest::Client> {
    Arc::new(reqwest::Client::new())
}

/// Generic JSON passthrough for OpenAI-compatible auxiliary endpoints (embeddings, image
/// generation, audio speech, ...). The model prefix selects the provider exactly like
/// `/v1/chat/completions`.
pub async fn passthrough(request: Request, suffix: &str) -> laravel::Result<Response> {
    passthrough_inner(request, suffix, false).await
}

/// Like [`passthrough`], but records successful video job responses under `kv/videoJobs`.
pub async fn passthrough_tracked(request: Request, suffix: &str) -> laravel::Result<Response> {
    passthrough_inner(request, suffix, true).await
}

async fn passthrough_inner(request: Request, suffix: &str, track_video: bool) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let _key_record = match authorize(&request).await {
        Ok(record) => record,
        Err(response) => return Ok(response),
    };
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(error_response(ClientFormat::OpenAi, 400, "Missing model"));
    };
    let targets = resolve_candidates(&model_str).await;
    if targets.is_empty() {
        return Ok(error_response(
            ClientFormat::OpenAi,
            400,
            &format!("Model not found: {model_str}"),
        ));
    }
    let mut last_error = None;
    for target in targets {
        let Some(upstream) = build_upstream(&target, false).await else {
            last_error = Some(format!("No credentials for provider {}", target.provider_alias));
            continue;
        };
        if upstream.format != UpstreamFormat::OpenAi {
            last_error = Some(format!(
                "Endpoint {suffix} is only supported for OpenAI-compatible providers"
            ));
            continue;
        }
        let url = match upstream.url.strip_suffix("/chat/completions") {
            Some(prefix) => format!("{prefix}{suffix}"),
            None => format!("{}{}", upstream.url.trim_end_matches('/'), suffix),
        };
        let mut forward = body.clone();
        if let Some(map) = forward.as_object_mut() {
            map.insert("model".into(), json!(target.upstream_model));
        }
        let proxy_client = match upstream.proxy.as_deref().and_then(|url| reqwest::Proxy::all(url).ok()) {
            Some(proxy) => reqwest::Client::builder().proxy(proxy).build().unwrap_or_default(),
            None => (*shared_client()).clone(),
        };
        match proxy_client
            .post(&url)
            .headers(upstream.headers)
            .json(&forward)
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                let json_body: Value = response.json().await.unwrap_or_else(|_| json!({}));
                if track_video && let Some(id) = json_body.get("id").and_then(Value::as_str) {
                    let _ = crate::services::storage::kv::put("videoJobs", id, &json_body).await;
                }
                return Ok(Response::new(Json(json_body)));
            }
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                last_error = Some(format!("Upstream returned {status}: {text}"));
            }
            Err(error) => last_error = Some(format!("Upstream request failed: {error}")),
        }
    }
    Ok(error_response(
        ClientFormat::OpenAi,
        502,
        &last_error.unwrap_or_else(|| "All upstream attempts failed".to_string()),
    ))
}

/// RTK: trim oversized tool outputs in a request body to `max` characters (head + tail).
pub fn compress_tool_outputs(body: &mut Value, max: usize) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for message in messages {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        let is_tool = role == "tool" || role == "function";
        match message.get_mut("content") {
            Some(Value::String(text)) if is_tool => {
                *text = truncate_tool_text(text, max);
            }
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                    if block_type == "tool_result" || block_type == "tool" {
                        match block.get_mut("content") {
                            Some(Value::String(text)) => *text = truncate_tool_text(text, max),
                            Some(Value::Array(inner)) => {
                                for part in inner {
                                    if let Some(Value::String(text)) = part.get_mut("text") {
                                        *text = truncate_tool_text(text, max);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn truncate_tool_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max / 2).collect();
    let tail: String = {
        let count = text.chars().count();
        text.chars().skip(count.saturating_sub(max / 2)).collect()
    };
    let omitted = text
        .chars()
        .count()
        .saturating_sub(head.chars().count() + tail.chars().count());
    format!("{head}\n...[RTK truncated {omitted} chars]...\n{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_url_uses_global_and_regional_hosts() {
        let global_conn = json!({
            "providerSpecificData": {
                "projectId": "my-proj",
                "location": "global"
            }
        });
        assert_eq!(
            vertex_url(
                "https://aiplatform.googleapis.com",
                Some(&global_conn),
                "gemini-2.5-pro"
            ),
            "https://aiplatform.googleapis.com/v1/projects/my-proj/locations/global/publishers/google/models/gemini-2.5-pro:generateContent"
        );

        let regional_conn = json!({
            "providerSpecificData": {
                "projectId": "my-proj",
                "location": "us-central1"
            }
        });
        assert_eq!(
            vertex_url("", Some(&regional_conn), "gemini-2.5-flash"),
            "https://us-central1-aiplatform.googleapis.com/v1/projects/my-proj/locations/us-central1/publishers/google/models/gemini-2.5-flash:generateContent"
        );
    }

    #[test]
    fn ollama_url_and_response_conversion() {
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/", UpstreamFormat::Ollama, "llama3"),
            "http://127.0.0.1:11434/api/chat"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/api/chat", UpstreamFormat::Ollama, "llama3"),
            "http://127.0.0.1:11434/api/chat"
        );

        let converted = ollama_to_openai_response(
            &json!({
                "message": { "role": "assistant", "content": "hello" },
                "done": true,
                "prompt_eval_count": 7,
                "eval_count": 3
            }),
            "llama3",
        );
        assert_eq!(converted["object"], "chat.completion");
        assert_eq!(converted["model"], "llama3");
        assert_eq!(converted["choices"][0]["message"]["content"], "hello");
        assert_eq!(converted["choices"][0]["finish_reason"], "stop");
        assert_eq!(converted["usage"]["prompt_tokens"], 7);
        assert_eq!(converted["usage"]["completion_tokens"], 3);
        assert_eq!(converted["usage"]["total_tokens"], 10);
    }

    #[test]
    fn upstream_model_id_prefers_override() {
        let entry = json!({
            "models": [
                { "id": "alias-a", "upstreamModelId": "real-model-a" },
                { "id": "alias-b" }
            ]
        });
        assert_eq!(providers::upstream_model_id(&entry, "alias-a"), "real-model-a");
        assert_eq!(providers::upstream_model_id(&entry, "alias-b"), "alias-b");
        assert_eq!(providers::upstream_model_id(&entry, "unknown"), "unknown");
    }
}
