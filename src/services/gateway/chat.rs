use std::collections::{BTreeMap, HashMap, HashSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use axum::body::Bytes;
use futures::{Stream, StreamExt};
use laravel::http::{Request, Response, Streamed};
use laravel::prelude::*;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::services::gateway::account_rotation;
use crate::services::gateway::claude_compat;
use crate::services::gateway::kiro;
use crate::services::gateway::oauth_refresh;
use crate::services::gateway::opencode;
use crate::services::gateway::providers;
use crate::services::gateway::translator;
use crate::services::storage::{api_keys, combos, provider_nodes, settings, usage};

const MAX_ACCOUNTS_PER_TARGET: usize = 32;

const DEFAULT_STREAM_HEADERS_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_STREAM_FIRST_CHUNK_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_STREAM_STALL_TIMEOUT_MS: u64 = 90_000;
const DEFAULT_STREAM_HEARTBEAT_INTERVAL_MS: u64 = 15_000;
const DEFAULT_STREAM_CLIENT_WRITE_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_STREAM_POST_FINISH_GRACE_MS: u64 = 5_000;
const DEFAULT_NON_STREAM_BODY_TIMEOUT_MS: u64 = 300_000;
const ERROR_BODY_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
struct StreamWatchConfig {
    headers_timeout: std::time::Duration,
    first_chunk_timeout: std::time::Duration,
    stall_timeout: std::time::Duration,
    heartbeat_interval: Option<std::time::Duration>,
    client_write_timeout: Option<std::time::Duration>,
    post_finish_grace: std::time::Duration,
    non_stream_body_timeout: std::time::Duration,
}

fn positive_setting_ms(settings: Option<&Value>, key: &str) -> Option<u64> {
    settings
        .and_then(|s| s.get(key))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
}

fn optional_setting_ms(settings: Option<&Value>, key: &str) -> Option<Option<u64>> {
    settings
        .and_then(|s| s.get(key))
        .and_then(Value::as_u64)
        .map(|v| (v > 0).then_some(v))
}

fn positive_env_ms(names: &[&str]) -> Option<u64> {
    for name in names {
        if let Ok(raw) = std::env::var(name)
            && let Ok(v) = raw.trim().parse::<u64>()
            && v > 0
        {
            return Some(v);
        }
    }
    None
}

fn optional_env_ms(name: &str) -> Option<Option<u64>> {
    let raw = std::env::var(name).ok()?;
    let v = raw.trim().parse::<u64>().ok()?;
    Some((v > 0).then_some(v))
}

impl StreamWatchConfig {
    fn resolve(settings: Option<&Value>, entry: Option<&Value>, use_bun_transport: bool) -> Self {
        let headers_env: &[&str] = if use_bun_transport {
            &[
                "STREAM_HEADERS_TIMEOUT_MS",
                "OPENCODE_TIMEOUT_MS",
                "FETCH_CONNECT_TIMEOUT_MS",
            ]
        } else {
            &["STREAM_HEADERS_TIMEOUT_MS", "FETCH_CONNECT_TIMEOUT_MS"]
        };
        let stall_env: &[&str] = if use_bun_transport {
            &["STREAM_STALL_TIMEOUT_MS", "OPENCODE_STREAM_IDLE_MS"]
        } else {
            &["STREAM_STALL_TIMEOUT_MS"]
        };
        let first_chunk_env: &[&str] = if use_bun_transport {
            &["STREAM_FIRST_CHUNK_TIMEOUT_MS", "OPENCODE_STREAM_IDLE_MS"]
        } else {
            &["STREAM_FIRST_CHUNK_TIMEOUT_MS"]
        };

        let headers_ms = positive_setting_ms(settings, "streamHeadersTimeoutMs")
            .or_else(|| positive_env_ms(headers_env))
            .or_else(|| {
                if use_bun_transport {
                    None
                } else {
                    entry.and_then(providers::timeout_ms)
                }
            })
            .unwrap_or(DEFAULT_STREAM_HEADERS_TIMEOUT_MS);
        let stall_ms = positive_setting_ms(settings, "streamStallTimeoutMs")
            .or_else(|| positive_env_ms(stall_env))
            .or_else(|| entry.and_then(providers::stall_timeout_ms))
            .unwrap_or(DEFAULT_STREAM_STALL_TIMEOUT_MS);
        let first_chunk_ms = positive_setting_ms(settings, "streamFirstChunkTimeoutMs")
            .or_else(|| positive_env_ms(first_chunk_env))
            .or_else(|| entry.and_then(providers::stall_timeout_ms))
            .unwrap_or(DEFAULT_STREAM_FIRST_CHUNK_TIMEOUT_MS);
        let post_finish_ms = positive_setting_ms(settings, "streamPostFinishGraceMs")
            .or_else(|| positive_env_ms(&["STREAM_POST_FINISH_GRACE_MS"]))
            .unwrap_or(DEFAULT_STREAM_POST_FINISH_GRACE_MS)
            .min(stall_ms);
        let non_stream_body_ms = positive_setting_ms(settings, "nonStreamBodyTimeoutMs")
            .or_else(|| positive_env_ms(&["NON_STREAM_BODY_TIMEOUT_MS"]))
            .unwrap_or(DEFAULT_NON_STREAM_BODY_TIMEOUT_MS);

        let heartbeat_ms = optional_setting_ms(settings, "streamHeartbeatIntervalMs")
            .or_else(|| optional_env_ms("STREAM_HEARTBEAT_INTERVAL_MS"))
            .unwrap_or(Some(DEFAULT_STREAM_HEARTBEAT_INTERVAL_MS));
        let client_write_ms = optional_setting_ms(settings, "streamClientWriteTimeoutMs")
            .or_else(|| optional_env_ms("STREAM_CLIENT_WRITE_TIMEOUT_MS"))
            .unwrap_or(Some(DEFAULT_STREAM_CLIENT_WRITE_TIMEOUT_MS));

        Self {
            headers_timeout: std::time::Duration::from_millis(headers_ms),
            first_chunk_timeout: std::time::Duration::from_millis(first_chunk_ms),
            stall_timeout: std::time::Duration::from_millis(stall_ms),
            heartbeat_interval: heartbeat_ms.map(std::time::Duration::from_millis),
            client_write_timeout: client_write_ms.map(std::time::Duration::from_millis),
            post_finish_grace: std::time::Duration::from_millis(post_finish_ms),
            non_stream_body_timeout: std::time::Duration::from_millis(non_stream_body_ms),
        }
    }
}

enum StreamFailure {
    Stalled { idle_ms: u64, phase: &'static str },
    Truncated,
    UpstreamError(String),
    ProtocolError { status: u16, message: String },
}

impl StreamFailure {
    fn describe(&self, model: &str) -> (u16, &'static str, &'static str, String) {
        match self {
            Self::Stalled { idle_ms, phase } => (
                504,
                "stream_stalled",
                "stream_stall",
                format!("Upstream stream stalled ({phase}) after {idle_ms}ms for {model}"),
            ),
            Self::Truncated => (
                502,
                "stream_truncated",
                "stream_truncated",
                format!("Upstream stream ended unexpectedly without finish_reason or [DONE] for {model}"),
            ),
            Self::UpstreamError(err) => (
                502,
                "stream_error",
                "stream_error",
                format!("Upstream stream error for {model}: {err}"),
            ),
            Self::ProtocolError { status, message } => {
                (*status, "upstream_stream_error", "stream_error", message.clone())
            }
        }
    }
}

fn stream_error_frame(client: ClientFormat, id: &str, model: &str, status: u16, code: &str, message: &str) -> String {
    match client {
        ClientFormat::OpenAi => format!(
            "data: {}\n\n",
            json!({
                "error": {
                    "message": message,
                    "type": "server_error",
                    "code": code,
                }
            })
        ),
        ClientFormat::Claude => format!(
            "event: error\ndata: {}\n\n",
            json!({
                "type": "error",
                "error": {
                    "type": "api_error",
                    "message": message,
                }
            })
        ),
        ClientFormat::Responses => format!(
            "data: {}\n\n",
            json!({
                "type": "response.failed",
                "response": {
                    "id": id,
                    "object": "response",
                    "status": "failed",
                    "model": model,
                    "error": {
                        "code": code,
                        "message": message,
                    }
                }
            })
        ),
        ClientFormat::Gemini => format!(
            "data: {}\n\n",
            json!({
                "error": {
                    "code": status,
                    "message": message,
                    "status": if status == 504 { "DEADLINE_EXCEEDED" } else { "INTERNAL" },
                }
            })
        ),
    }
}

fn line_is_non_progress_keepalive(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') || trimmed == "event: ping" {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("data:") {
        let data = rest.trim();
        if data.is_empty() {
            return true;
        }
        if let Ok(val) = serde_json::from_str::<Value>(data) {
            return val.get("type").and_then(Value::as_str) == Some("ping");
        }
    }
    false
}

fn buffer_has_non_comment_data(buf: &[u8]) -> bool {
    let mut start = 0;
    while start < buf.len() && buf[start].is_ascii_whitespace() {
        start += 1;
    }
    start < buf.len() && buf[start] != b':'
}

fn is_timeout_error_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("timeout")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClientFormat {
    OpenAi,
    Claude,
    Responses,
    Gemini,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UpstreamFormat {
    OpenAi,
    Claude,
    Gemini,
    Vertex,
    Antigravity,
    Kiro,
    OpenAiResponses,
    Ollama,
}

struct Target {
    provider_alias: String,
    provider_entry: Option<&'static Value>,
    model_id: String,
    is_combo: bool,
    /// Model id sent upstream (`upstreamModelId` when the registry declares one).
    upstream_model: String,
    /// Custom `providerNodes` overrides when the alias is a user-defined node.
    node_provider_id: Option<String>,
    node_base_url: Option<String>,
    node_format: Option<UpstreamFormat>,
    node_headers: Option<Value>,
}

struct UpstreamAuth {
    headers: HeaderMap,
    url: String,
    fallback_urls: Vec<String>,
    format: UpstreamFormat,
    connection_id: Option<String>,
    connection: Option<Value>,
    proxy: Option<super::proxy::ProxyResolution>,
    force_stream: bool,
    provider_id: String,
    use_bun_transport: bool,
    opencode_session: Option<String>,
    reasoning_alias_fields: bool,
}

enum UpstreamResponse {
    Reqwest(reqwest::Response),
    Bun(Box<opencode::BunResponse>),
}

impl UpstreamResponse {
    fn status(&self) -> reqwest::StatusCode {
        match self {
            Self::Reqwest(r) => r.status(),
            Self::Bun(b) => b.status(),
        }
    }

    fn content_type(&self) -> String {
        match self {
            Self::Reqwest(r) => r
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase(),
            Self::Bun(b) => b.content_type(),
        }
    }

    async fn text(self) -> String {
        match self {
            Self::Reqwest(r) => r.text().await.unwrap_or_default(),
            Self::Bun(b) => b.text().await,
        }
    }

    async fn bytes(self) -> Vec<u8> {
        match self {
            Self::Reqwest(r) => r.bytes().await.map(|b| b.to_vec()).unwrap_or_default(),
            Self::Bun(b) => b.bytes().await,
        }
    }

    fn bytes_stream(self) -> Pin<Box<dyn Stream<Item = Result<Bytes, String>> + Send>> {
        match self {
            Self::Reqwest(r) => Box::pin(r.bytes_stream().map(|res| res.map_err(|e| e.to_string()))),
            Self::Bun(b) => b.bytes_stream(),
        }
    }
}

impl UpstreamAuth {
    fn proxy_url(&self) -> Option<&str> {
        self.proxy.as_ref().map(|p| p.url.as_str())
    }
}

fn strip_marker(model: &str) -> &str {
    model.strip_suffix("[1m]").unwrap_or(model)
}

fn combo_rotation_cursors() -> &'static Mutex<HashMap<String, usize>> {
    static CURSORS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    CURSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

const MAX_COMBO_RESOLVE_DEPTH: usize = 4;

fn resolve_combo_strategy_from_settings(settings_value: &Value, combo_name: &str) -> String {
    settings_value
        .get("comboStrategies")
        .and_then(|s| s.get(combo_name))
        .and_then(|c| c.get("fallbackStrategy"))
        .or_else(|| settings_value.get("comboStrategy"))
        .and_then(Value::as_str)
        .unwrap_or("fallback")
        .to_string()
}

fn dedup_targets(targets: Vec<Target>) -> Vec<Target> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let key = (target.provider_alias.clone(), target.model_id.clone());
        if seen.insert(key) {
            out.push(target);
        }
    }
    out
}

fn resolve_candidates_inner<'a>(
    model_str: &'a str,
    visited_combos: &'a mut HashSet<String>,
    depth: usize,
) -> Pin<Box<dyn std::future::Future<Output = Vec<Target>> + Send + 'a>> {
    Box::pin(async move {
        let model = strip_marker(model_str.trim());
        if model.is_empty() {
            return Vec::new();
        }

        // Combo lookup first.
        if depth < MAX_COMBO_RESOLVE_DEPTH
            && !visited_combos.contains(model)
            && let Ok(Some(combo)) = combos::find_by_name(model).await
        {
            visited_combos.insert(model.to_string());
            let mut targets = Vec::new();
            if let Some(list) = combo.get("models").and_then(Value::as_array) {
                for item in list {
                    let member = item
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| item.get("model").and_then(Value::as_str).map(str::to_string))
                        .or_else(|| item.get("id").and_then(Value::as_str).map(str::to_string));
                    if let Some(member) = member {
                        let mut resolved = resolve_candidates_inner(&member, visited_combos, depth + 1).await;
                        for target in &mut resolved {
                            target.is_combo = true;
                        }
                        targets.append(&mut resolved);
                    }
                }
            }
            visited_combos.remove(model);
            let mut targets = dedup_targets(targets);
            if !targets.is_empty() {
                if depth == 0
                    && targets.len() > 1
                    && let Ok(settings_value) = settings::read().await
                    && resolve_combo_strategy_from_settings(&settings_value, model) == "round-robin"
                {
                    let len = targets.len();
                    let idx = {
                        let mut cursors = combo_rotation_cursors().lock().unwrap_or_else(|e| e.into_inner());
                        let entry = cursors.entry(model.to_string()).or_insert(0);
                        let current = *entry % len;
                        *entry = current.wrapping_add(1);
                        current
                    };
                    targets.rotate_left(idx);
                }
                return targets;
            }
        }

        // Model aliases from settings (`modelAliases: { alias: "provider/model" }`).
        if depth < MAX_COMBO_RESOLVE_DEPTH
            && let Ok(settings_value) = settings::read().await
            && let Some(mapped) = settings_value
                .get("modelAliases")
                .and_then(|aliases| aliases.get(model))
                .and_then(Value::as_str)
            && mapped.trim() != model
        {
            let resolved = resolve_candidates_inner(mapped, visited_combos, depth + 1).await;
            if !resolved.is_empty() {
                return resolved;
            }
        }

        resolve_single(model).await
    })
}

async fn resolve_candidates(model_str: &str) -> Vec<Target> {
    let mut visited = HashSet::new();
    resolve_candidates_inner(model_str, &mut visited, 0).await
}

async fn resolve_single(model: &str) -> Vec<Target> {
    if let Some((alias, rest)) = model.split_once('/') {
        if let Some(entry) = providers::find(alias) {
            return vec![Target {
                provider_alias: providers::alias_of(entry).to_string(),
                provider_entry: Some(entry),
                model_id: rest.to_string(),
                is_combo: false,
                upstream_model: providers::upstream_model_id(entry, rest),
                node_provider_id: None,
                node_base_url: None,
                node_format: None,
                node_headers: None,
            }];
        }
        if let Ok(nodes) = provider_nodes::list().await
            && let Some(node) = nodes.into_iter().find(|n| {
                n.get("prefix").and_then(Value::as_str) == Some(alias)
                    || n.get("id").and_then(Value::as_str) == Some(alias)
            })
        {
            let node_type = node.get("type").and_then(Value::as_str).unwrap_or("");
            let api_type = node.get("apiType").and_then(Value::as_str).unwrap_or("");
            let node_format = if node_type == "anthropic-compatible" {
                UpstreamFormat::Claude
            } else if api_type == "responses" {
                UpstreamFormat::OpenAiResponses
            } else {
                UpstreamFormat::OpenAi
            };
            return vec![Target {
                provider_alias: alias.to_string(),
                provider_entry: None,
                model_id: rest.to_string(),
                is_combo: false,
                upstream_model: rest.to_string(),
                node_provider_id: node.get("id").and_then(Value::as_str).map(str::to_string),
                node_base_url: node.get("baseUrl").and_then(Value::as_str).map(str::to_string),
                node_format: Some(node_format),
                node_headers: node.get("customHeaders").cloned(),
            }];
        }
        // Unknown provider prefix: may be a custom/compatible provider connection.
        return vec![Target {
            provider_alias: alias.to_string(),
            provider_entry: None,
            model_id: rest.to_string(),
            is_combo: false,
            upstream_model: rest.to_string(),
            node_provider_id: None,
            node_base_url: None,
            node_format: None,
            node_headers: None,
        }];
    }

    // Bare model id: find a provider (from cached live catalog or registry seed) that lists it.
    for entry in providers::all() {
        let alias = providers::alias_of(entry);
        if super::model_catalog::models_or_seed(entry)
            .await
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(model))
        {
            return vec![Target {
                provider_alias: alias.to_string(),
                provider_entry: Some(entry),
                model_id: model.to_string(),
                is_combo: false,
                upstream_model: providers::upstream_model_id(entry, model),
                node_provider_id: None,
                node_base_url: None,
                node_format: None,
                node_headers: None,
            }];
        }
    }
    Vec::new()
}

async fn find_connections(provider_alias: &str, provider_id: &str, model_id: &str) -> Vec<Value> {
    account_rotation::select_ordered_connections(provider_alias, provider_id, Some(model_id))
        .await
        .connections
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

fn apply_auth(
    headers: &mut HeaderMap,
    entry: Option<&Value>,
    secret: &str,
    format: UpstreamFormat,
    auth_type: Option<&str>,
) {
    let transport = entry.and_then(|e| e.get("transport"));
    let auth = transport.and_then(|t| t.get("auth"));

    let mut applied = false;
    if let Some(auth) = auth {
        let node = if auth_type == Some("oauth") {
            auth.get("oauth").or_else(|| auth.get("apiKey")).or(Some(auth))
        } else if auth_type == Some("apikey") {
            auth.get("apiKey").or_else(|| auth.get("oauth")).or(Some(auth))
        } else if auth.get("apiKey").is_some() {
            auth.get("apiKey")
        } else if auth.get("oauth").is_some() {
            auth.get("oauth")
        } else {
            Some(auth)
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
    if format == UpstreamFormat::Gemini && auth_type != Some("oauth") {
        headers.remove(reqwest::header::AUTHORIZATION);
        if let Ok(value) = HeaderValue::from_str(secret) {
            headers.insert(HeaderName::from_static("x-goog-api-key"), value);
        }
    }
    if format == UpstreamFormat::Antigravity {
        let bearer = format!("Bearer {secret}");
        if let Ok(value) = HeaderValue::from_str(&bearer) {
            headers.insert(reqwest::header::AUTHORIZATION, value);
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
        "antigravity" => UpstreamFormat::Antigravity,
        "kiro" => UpstreamFormat::Kiro,
        "openai-responses" => UpstreamFormat::OpenAiResponses,
        "ollama" => UpstreamFormat::Ollama,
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
        UpstreamFormat::OpenAiResponses => {
            if trimmed.ends_with("/responses") {
                trimmed.to_string()
            } else if trimmed.ends_with("/v1") || trimmed.contains("/v1/") {
                format!("{trimmed}/responses")
            } else {
                format!("{trimmed}/v1/responses")
            }
        }
        UpstreamFormat::Antigravity => {
            if trimmed.contains("/v1internal:") {
                trimmed.to_string()
            } else {
                format!("{trimmed}/v1internal:generateContent")
            }
        }
        // Vertex & Kiro URLs are assembled in `build_upstream_for_connection`.
        UpstreamFormat::Vertex | UpstreamFormat::Kiro => trimmed.to_string(),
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
    if done {
        state.saw_finish_reason = true;
        state.upstream_done = true;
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

fn apply_codebuddy_headers(headers: &mut HeaderMap, connection: Option<&Value>) {
    let conv_id = uuid::Uuid::new_v4().to_string();
    let req_id = uuid::Uuid::new_v4().simple().to_string();
    let msg_id = uuid::Uuid::new_v4().simple().to_string();
    let trace_id = uuid::Uuid::new_v4().simple().to_string();
    let span_id = &uuid::Uuid::new_v4().simple().to_string()[..16];
    let parent_id = &uuid::Uuid::new_v4().simple().to_string()[..16];

    let set = |h: &mut HeaderMap, k: &'static str, v: &str| {
        if let Ok(val) = HeaderValue::from_str(v) {
            h.insert(HeaderName::from_static(k), val);
        }
    };
    set(headers, "x-conversation-id", &conv_id);
    set(headers, "x-conversation-request-id", &req_id);
    set(headers, "x-root-request-id", &req_id);
    set(headers, "x-conversation-message-id", &msg_id);
    set(headers, "x-request-id", &msg_id);
    set(headers, "traceparent", &format!("00-{trace_id}-{span_id}-01"));
    set(headers, "b3", &format!("{trace_id}-{span_id}-1-{parent_id}"));
    set(headers, "x-b3-traceid", &trace_id);
    set(headers, "x-b3-spanid", span_id);
    set(headers, "x-b3-parentspanid", parent_id);
    set(headers, "x-b3-sampled", "1");
    set(headers, "x-trace-id", &trace_id);
    set(
        headers,
        "baggage",
        &format!("codebuddy.session_id={conv_id},codebuddy.conversation_request_id={req_id}"),
    );
    let user_id = connection
        .and_then(|c| c.get("providerSpecificData"))
        .and_then(|d| d.get("userId").or_else(|| d.get("uid")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            connection
                .and_then(|c| c.get("apiKey"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|k| format!("anonymous_{k}"))
        })
        .unwrap_or_default();
    set(headers, "x-user-id", &user_id);
}

fn include_stream_usage(body: &mut Value) {
    let Some(map) = body.as_object_mut() else { return };
    match map.entry("stream_options").or_insert_with(|| json!({})) {
        Value::Object(options) => {
            options.insert("include_usage".into(), json!(true));
        }
        options => *options = json!({ "include_usage": true }),
    }
}

const TOKENROUTER_NON_STREAM_MAX_TOKENS: u64 = 65_536;

/// TokenRouter rejects `reasoning_effort` outside `{none, low, high, max}` and
/// non-streaming requests with output tokens above 65536.
fn normalize_tokenrouter_body(body: &mut Value) {
    let Some(map) = body.as_object_mut() else { return };
    if let Some(raw) = map.get("reasoning_effort").and_then(Value::as_str) {
        let mapped = match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Some("none"),
            "low" | "minimal" => Some("low"),
            "high" | "medium" | "auto" | "default" => Some("high"),
            "max" | "xhigh" | "ultra" => Some("max"),
            _ => None,
        };
        match mapped {
            Some(value) => {
                map.insert("reasoning_effort".into(), json!(value));
            }
            None => {
                map.remove("reasoning_effort");
            }
        }
    }
    let is_stream = map.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if !is_stream {
        for key in ["max_tokens", "max_completion_tokens"] {
            if let Some(val) = map.get(key).and_then(Value::as_u64)
                && val > TOKENROUTER_NON_STREAM_MAX_TOKENS
            {
                map.insert(key.into(), json!(TOKENROUTER_NON_STREAM_MAX_TOKENS));
            }
        }
    }
}

pub const DEEPAI_CODE_LANE: &str = "10";
/// Measured usable prompt budget for DeepAI Code. Verified 0.3.63 sends
/// `X-DeepAI-Code-Theos: 10`; upstream silently empties or front-truncates
/// threads past ~50k tokens.
pub const DEEPAI_CODE_CONTEXT_BUDGET: usize = 50_000;
const DEEPAI_CODE_SYSTEM_FILLER: &str = "You are DeepAI Code.";

fn estimate_deepai_content_tokens(content: &Value) -> usize {
    match content {
        Value::Null => 0,
        Value::String(s) => s.len().div_ceil(4),
        Value::Array(items) => items
            .iter()
            .map(|part| match part {
                Value::Object(obj) => {
                    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
                    if matches!(kind, "image" | "image_url" | "input_image") {
                        1200
                    } else if let Some(text) = obj.get("text").and_then(Value::as_str) {
                        text.len().div_ceil(4)
                    } else if let Some(inner) = obj.get("content").and_then(Value::as_str) {
                        inner.len().div_ceil(4)
                    } else {
                        serde_json::to_string(part).map(|s| s.len().div_ceil(4)).unwrap_or(16)
                    }
                }
                _ => 1,
            })
            .sum(),
        Value::Object(_) => serde_json::to_string(content).map(|s| s.len().div_ceil(4)).unwrap_or(0),
        _ => 0,
    }
}

/// Rough prompt token estimate covering messages/input, tool payloads, reasoning
/// replay fields, tool schemas, and `/responses` instructions.
pub fn estimate_deepai_code_tokens(body: &Value) -> usize {
    let Some(map) = body.as_object() else { return 0 };
    let mut total = 0usize;
    let list = map
        .get("messages")
        .or_else(|| map.get("input"))
        .and_then(Value::as_array);
    if let Some(items) = list {
        for msg in items {
            let Some(m) = msg.as_object() else { continue };
            total += 4;
            if let Some(content) = m.get("content") {
                total += estimate_deepai_content_tokens(content);
            }
            for field in [
                "tool_calls",
                "function_call",
                "tool_use",
                "tool_result",
                "reasoning_details",
            ] {
                if let Some(val) = m.get(field) {
                    total += estimate_deepai_content_tokens(val);
                }
            }
            if let Some(rc) = m.get("reasoning_content").and_then(Value::as_str) {
                total += rc.len().div_ceil(4);
            }
        }
    }
    if let Some(tools) = map.get("tools") {
        total += estimate_deepai_content_tokens(tools);
    }
    if let Some(instructions) = map.get("instructions").and_then(Value::as_str) {
        total += instructions.len().div_ceil(4);
    }
    total
}

/// Reject oversized DeepAI Code prompts with a clear error instead of letting
/// upstream silently drop the oldest turns.
pub fn check_deepai_code_context_fits(body: &Value) -> Result<usize, String> {
    let estimated = estimate_deepai_code_tokens(body);
    if estimated <= DEEPAI_CODE_CONTEXT_BUDGET {
        return Ok(estimated);
    }
    Err(format!(
        "Prompt is ~{estimated} tokens, but DeepAI Code only answers up to {DEEPAI_CODE_CONTEXT_BUDGET} \
         (the provider advertises more and then silently drops the oldest turns). \
         Compact the conversation or start a new one."
    ))
}

pub fn deepai_code_machine_id() -> &'static str {
    static MACHINE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MACHINE_ID.get_or_init(|| {
        use sha2::{Digest, Sha256};
        let raw = std::fs::read_to_string("/etc/machine-id")
            .or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
            .unwrap_or_else(|_| {
                let host = std::env::var("HOSTNAME")
                    .or_else(|_| std::env::var("COMPUTERNAME"))
                    .unwrap_or_else(|_| "unknown".to_string());
                format!("{host}|{}|{}", std::env::consts::OS, std::env::consts::ARCH)
            });
        let normalized = raw.trim().to_ascii_lowercase();
        hex::encode(Sha256::digest(normalized.as_bytes()))
    })
}

pub fn deepai_code_instance_id() -> &'static str {
    static INSTANCE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTANCE_ID.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}

pub fn deepai_code_session_id() -> &'static str {
    static SESSION_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SESSION_ID.get_or_init(|| {
        let hex_id = uuid::Uuid::new_v4().simple().to_string();
        format!("ses_{}", &hex_id[..24])
    })
}

/// Apply DeepAI Code lane, device fingerprint, and session affinity headers.
/// Upstream rejects requests without `X-DeepAI-Code-Theos` with HTTP 426.
pub fn apply_deepai_code_headers(headers: &mut HeaderMap) {
    let set = |h: &mut HeaderMap, k: &'static str, v: &str| {
        if let Ok(val) = HeaderValue::from_str(v) {
            h.insert(HeaderName::from_static(k), val);
        }
    };
    set(headers, "x-deepai-code-theos", DEEPAI_CODE_LANE);
    set(headers, "x-deepai-code-machine", deepai_code_machine_id());
    set(headers, "x-deepai-code-instance", deepai_code_instance_id());
    set(headers, "x-session-affinity", deepai_code_session_id());
    if !headers.contains_key(reqwest::header::USER_AGENT) {
        set(headers, "user-agent", "9router/1.0");
    }
}

/// Normalize DeepAI Code request bodies to match the upstream wire contract:
/// - `supportsDeveloperRole: false` (rewrite `developer` role to `system`)
/// - leading `system` turn on chat, non-empty `instructions` on `/responses`
/// - `requiresReasoningContentOnAssistantMessages: true` (ensure `reasoning_content` on assistant `tool_calls`)
/// - `supportsStrictMode: false` (strip `strict` from tool definitions)
pub fn prepare_deepai_code_body(body: &mut Value) {
    let Some(map) = body.as_object_mut() else { return };
    if let Some(tools) = map.get_mut("tools").and_then(Value::as_array_mut) {
        for tool in tools.iter_mut() {
            if let Some(obj) = tool.as_object_mut() {
                obj.remove("strict");
                if let Some(func) = obj.get_mut("function").and_then(Value::as_object_mut) {
                    func.remove("strict");
                }
            }
        }
    }
    if let Some(messages) = map.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages.iter_mut() {
            if let Some(obj) = msg.as_object_mut() {
                if obj.get("role").and_then(Value::as_str) == Some("developer") {
                    obj.insert("role".into(), json!("system"));
                }
                if obj.get("role").and_then(Value::as_str) == Some("assistant")
                    && obj
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|t| !t.is_empty())
                    && !obj.get("reasoning_content").is_some_and(Value::is_string)
                {
                    obj.insert("reasoning_content".into(), json!(""));
                }
            }
        }
        let first_role = messages
            .first()
            .and_then(|m| m.get("role"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if first_role != "system" {
            messages.insert(0, json!({ "role": "system", "content": DEEPAI_CODE_SYSTEM_FILLER }));
        }
        return;
    }
    if map.contains_key("input") {
        let has_instructions = map
            .get("instructions")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !has_instructions {
            map.insert("instructions".into(), json!(DEEPAI_CODE_SYSTEM_FILLER));
        }
    }
}

fn clamp_codebuddy_effort(raw: &str, model: &str) -> String {
    let bare = model.rsplit('/').next().unwrap_or(model);
    let bare = bare
        .rfind('(')
        .filter(|_| bare.ends_with(')'))
        .map(|i| bare[..i].trim_end())
        .unwrap_or(bare)
        .to_ascii_lowercase();
    let effort = raw.trim().to_ascii_lowercase();
    match bare.as_str() {
        "deepseek-v4.1-flash"
        | "deepseek-v4.1-flash-sg"
        | "deepseek-v4-pro"
        | "glm-5.3"
        | "glm-5.3-flash"
        | "kimi-k2.8-preview"
        | "kimi-k3-1" => match effort.as_str() {
            "minimal" | "low" => "low",
            "xhigh" | "ultra" | "max" => "max",
            _ => "high",
        },
        "glm-5.2" => match effort.as_str() {
            "xhigh" | "max" | "ultra" => "xhigh",
            _ => "high",
        },
        "hy4-preview" => "high",
        "hy3" => match effort.as_str() {
            "minimal" | "low" => "low",
            _ => "high",
        },
        _ => match effort.as_str() {
            "low" | "minimal" => "low",
            "medium" => "medium",
            _ => "high",
        },
    }
    .to_string()
}

fn strip_codebuddy_schema_meta(node: Value) -> Value {
    match node {
        Value::Array(items) => Value::Array(items.into_iter().map(strip_codebuddy_schema_meta).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(k.as_str(), "$schema" | "exclusiveMinimum" | "exclusiveMaximum") {
                    continue;
                }
                out.insert(k, strip_codebuddy_schema_meta(v));
            }
            if out.get("type").and_then(Value::as_str) == Some("object")
                && out.get("properties").is_none_or(Value::is_null)
            {
                out.insert("properties".into(), json!({}));
            }
            Value::Object(out)
        }
        other => other,
    }
}

fn flatten_codebuddy_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|p| {
                if p.get("type").and_then(Value::as_str) == Some("text") {
                    p.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn strip_codebuddy_message_fields(msg: &serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    let mut cleaned = serde_json::Map::new();
    for (k, v) in msg {
        if matches!(
            k.as_str(),
            "role"
                | "content"
                | "name"
                | "tool_calls"
                | "tool_call_id"
                | "refusal"
                | "audio"
                | "function_call"
                | "reasoning"
                | "reasoning_content"
                | "extra_fields"
        ) {
            cleaned.insert(k.clone(), v.clone());
        }
    }
    cleaned
}

fn is_gif_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("data:image/gif") || lower.split(['?', '#']).next().is_some_and(|p| p.ends_with(".gif"))
}

fn sanitize_codebuddy_user_blocks(blocks: &[Value]) -> Value {
    let mut out = Vec::new();
    for part in blocks {
        let Some(p) = part.as_object() else { continue };
        let part_type = p.get("type").and_then(Value::as_str).unwrap_or("");
        if part_type == "text" {
            let text = p.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            if !text.is_empty() {
                out.push(json!({ "type": "text", "text": text }));
            }
        } else if part_type == "image_url" {
            let url = p
                .get("image_url")
                .and_then(|v| v.get("url"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !url.is_empty() && is_gif_url(url) {
                out.push(json!({
                    "type": "text",
                    "text": "[GIF omitted: model does not accept image/gif input]"
                }));
            } else if let Some(img) = p.get("image_url") {
                out.push(json!({ "type": "image_url", "image_url": img.clone() }));
            }
        } else if !part_type.is_empty() {
            let mut kept = serde_json::Map::new();
            for (k, v) in p {
                if k == "type" || k == "text" || k == part_type {
                    kept.insert(k.clone(), v.clone());
                }
            }
            out.push(Value::Object(kept));
        }
    }
    if out.is_empty() {
        json!([{ "type": "text", "text": "" }])
    } else {
        Value::Array(out)
    }
}

fn normalize_codebuddy_tool_calls(tool_calls: Option<&Value>) -> Option<Vec<Value>> {
    let calls = tool_calls?.as_array()?;
    let mut out = Vec::new();
    for (i, tc) in calls.iter().enumerate() {
        let Some(t) = tc.as_object() else { continue };
        let Some(fn_obj) = t.get("function").and_then(Value::as_object) else {
            continue;
        };
        let name = fn_obj.get("name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let id = t
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{i}_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let args = match fn_obj.get("arguments") {
            Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
                Ok(Value::String(inner)) => match serde_json::from_str::<Value>(&inner) {
                    Ok(Value::Object(_)) => inner,
                    _ => s.clone(),
                },
                Ok(_) => s.clone(),
                Err(_) => "{}".to_string(),
            },
            Some(v @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
            _ => "{}".to_string(),
        };
        let mut next_fn = fn_obj.clone();
        next_fn.insert("name".into(), json!(name));
        next_fn.insert("arguments".into(), json!(args));
        let mut next_tc = t.clone();
        next_tc.insert("id".into(), json!(id));
        next_tc.insert("type".into(), json!("function"));
        next_tc.insert("function".into(), Value::Object(next_fn));
        out.push(Value::Object(next_tc));
    }
    (!out.is_empty()).then_some(out)
}

fn reconcile_codebuddy_tool_pairs(messages: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    let mut i = 0;
    while i < messages.len() {
        let msg = &messages[i];
        if msg.get("role").and_then(Value::as_str) == Some("tool") {
            i += 1;
            continue;
        }
        out.push(msg.clone());
        let expected_ids: Vec<String> = if msg.get("role").and_then(Value::as_str) == Some("assistant") {
            msg.get("tool_calls")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|tc| tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if !expected_ids.is_empty() {
            let expected: std::collections::HashSet<&str> = expected_ids.iter().map(String::as_str).collect();
            let mut seen = std::collections::HashSet::new();
            while i + 1 < messages.len() && messages[i + 1].get("role").and_then(Value::as_str) == Some("tool") {
                i += 1;
                let reply = &messages[i];
                let tc_id = reply.get("tool_call_id").and_then(Value::as_str).unwrap_or("");
                if !tc_id.is_empty() && expected.contains(tc_id) && seen.insert(tc_id.to_string()) {
                    out.push(reply.clone());
                }
            }
            for id in expected_ids {
                if !seen.contains(id.as_str()) {
                    out.push(json!({
                        "role": "tool",
                        "tool_call_id": id,
                        "content": "[No response received]",
                    }));
                }
            }
        }
        i += 1;
    }
    out
}

fn prepare_codebuddy_body(body: &mut Value, model: &str) {
    include_stream_usage(body);
    let Some(map) = body.as_object_mut() else { return };
    map.insert("stream".into(), json!(true));

    let bare = model.rsplit('/').next().unwrap_or(model).to_ascii_lowercase();
    let is_gpt_reasoning = bare.starts_with("gpt-5") || bare.starts_with("gpt-6");
    let is_hy = bare.starts_with("hy3") || bare.starts_with("hy4");

    if is_gpt_reasoning {
        map.remove("temperature");
    } else if !map.contains_key("temperature") {
        map.insert("temperature".into(), if is_hy { json!(0.9) } else { json!(1) });
    }
    if is_hy && !map.contains_key("top_p") {
        map.insert("top_p".into(), json!(1));
    }
    if !map.contains_key("max_tokens") && !map.contains_key("max_completion_tokens") {
        map.insert("max_tokens".into(), json!(24000));
    }
    map.entry("cache_retention").or_insert_with(|| json!("long"));
    if !map.contains_key("reasoning_effort")
        && let Some(eff) = map
            .get("reasoning")
            .and_then(|r| r.get("effort"))
            .and_then(Value::as_str)
    {
        map.insert("reasoning_effort".into(), json!(eff));
    }
    map.remove("reasoning");
    if map.get("stop").and_then(Value::as_array).is_some_and(Vec::is_empty) {
        map.remove("stop");
    }

    if let Some(raw_eff) = map.get("reasoning_effort").and_then(Value::as_str).map(str::to_string) {
        let lower = raw_eff.trim().to_ascii_lowercase();
        if lower == "none" || lower == "off" {
            map.remove("reasoning_effort");
        } else {
            map.insert("reasoning_effort".into(), json!(clamp_codebuddy_effort(&lower, model)));
            map.entry("reasoning_summary").or_insert_with(|| json!("auto"));
        }
    }

    if let Some(Value::Array(tools)) = map.remove("tools") {
        let cleaned_tools: Vec<Value> = tools
            .into_iter()
            .filter_map(|t| {
                let mut obj = t.as_object()?.clone();
                let mut fn_obj = obj.get("function")?.as_object()?.clone();
                let name = fn_obj.get("name").and_then(Value::as_str).unwrap_or("");
                if name.is_empty() {
                    return None;
                }
                let params = fn_obj
                    .remove("parameters")
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                fn_obj.insert("parameters".into(), strip_codebuddy_schema_meta(params));
                obj.insert("function".into(), Value::Object(fn_obj));
                Some(Value::Object(obj))
            })
            .collect();
        if !cleaned_tools.is_empty() {
            map.insert("tools".into(), Value::Array(cleaned_tools));
        }
    }
    if map.get("tools").and_then(Value::as_array).is_none_or(Vec::is_empty) {
        map.remove("tool_choice");
    }

    let mut system_parts = Vec::new();
    let mut non_system = Vec::new();
    if let Some(Value::Array(messages)) = map.remove("messages") {
        for msg in messages {
            let Some(obj) = msg.as_object() else { continue };
            let role = obj.get("role").and_then(Value::as_str).unwrap_or("");
            if role == "system" || role == "developer" {
                let txt = flatten_codebuddy_text(obj.get("content"));
                if !txt.trim().is_empty() {
                    system_parts.push(txt);
                }
                continue;
            }
            let mut cleaned = strip_codebuddy_message_fields(obj);
            match role {
                "assistant" => {
                    let content = flatten_codebuddy_text(cleaned.get("content"));
                    let valid_calls = normalize_codebuddy_tool_calls(cleaned.get("tool_calls"));
                    let has_reasoning = cleaned
                        .get("reasoning_content")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                        || cleaned
                            .get("reasoning")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty());
                    if content.is_empty() && valid_calls.is_none() && !has_reasoning {
                        continue;
                    }
                    cleaned.insert("content".into(), json!(content));
                    if let Some(calls) = valid_calls {
                        cleaned.insert("tool_calls".into(), Value::Array(calls));
                    } else {
                        cleaned.remove("tool_calls");
                    }
                }
                "tool" => {
                    let content = flatten_codebuddy_text(cleaned.get("content"));
                    cleaned.insert("content".into(), json!(content));
                }
                "user" => {
                    let content = match cleaned.get("content") {
                        Some(Value::String(s)) => json!([{ "type": "text", "text": s }]),
                        Some(Value::Array(blocks)) => sanitize_codebuddy_user_blocks(blocks),
                        _ => json!([{ "type": "text", "text": "" }]),
                    };
                    cleaned.insert("content".into(), content);
                }
                _ => {}
            }
            non_system.push(Value::Object(cleaned));
        }
    }
    let mut reconciled = reconcile_codebuddy_tool_pairs(non_system);
    if reconciled.len() > 1
        && let Some(last) = reconciled.last()
        && last.get("role").and_then(Value::as_str) == Some("assistant")
        && last
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    {
        reconciled.pop();
    }
    let last_role = reconciled
        .last()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let system_text = if system_parts.is_empty() {
        "You are a helpful AI assistant.".to_string()
    } else {
        system_parts.join("\n\n")
    };
    let mut final_messages = Vec::with_capacity(reconciled.len() + 1);
    final_messages.push(json!({ "role": "system", "content": system_text }));
    final_messages.extend(reconciled);
    map.insert("messages".into(), Value::Array(final_messages));

    let meta = json!({
        "schemaVersion": 1,
        "harnessVersion": "2.192.0",
        "stepIndex": 0,
        "contextWindowId": uuid::Uuid::new_v4().to_string(),
        "agent": { "depth": 0 },
    });
    let mut extra_vars = map
        .get("extra_vars")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    extra_vars
        .entry("harnessMetadata")
        .or_insert_with(|| json!(meta.to_string()));
    if last_role == "user" {
        extra_vars.entry("initiator").or_insert_with(|| json!("user"));
        extra_vars.entry("interactionType").or_insert_with(|| json!("prompt"));
    }
    map.insert("extra_vars".into(), Value::Object(extra_vars));
}

async fn build_upstream_for_connection(
    target: &Target,
    initial_connection: Option<Value>,
    client_stream: bool,
    excluded_pool_ids: &[String],
    downstream: &opencode::DownstreamHeaders,
) -> Option<UpstreamAuth> {
    let entry = target.provider_entry;
    let provider_id = target
        .node_provider_id
        .clone()
        .or_else(|| entry.map(|e| providers::id_of(e).to_string()))
        .unwrap_or_else(|| target.provider_alias.clone());
    let mut format = target
        .node_format
        .or_else(|| entry.map(format_from_entry))
        .unwrap_or(UpstreamFormat::OpenAi);
    let mut force_stream = entry.is_some_and(providers::force_stream)
        || matches!(format, UpstreamFormat::Kiro | UpstreamFormat::OpenAiResponses);
    let is_opencode = opencode::is_opencode_family(&provider_id);
    let upstream_stream = client_stream || force_stream;
    let no_auth = entry.is_some_and(providers::no_auth);

    let target_hint = target
        .node_base_url
        .as_deref()
        .or_else(|| {
            initial_connection.as_ref().and_then(|c| {
                c.get("baseUrl").and_then(Value::as_str).or_else(|| {
                    c.get("providerSpecificData")
                        .and_then(|d| d.get("baseUrl"))
                        .and_then(Value::as_str)
                })
            })
        })
        .or_else(|| entry.and_then(providers::base_url));
    let proxy = super::proxy::resolve_proxy_for_request(
        &provider_id,
        initial_connection.as_ref(),
        target_hint,
        excluded_pool_ids,
    )
    .await;
    let mut connection = initial_connection;
    if let Some(current) = &connection
        && let Some(refreshed) =
            oauth_refresh::refresh_if_needed(&provider_id, entry, current, false, proxy.as_ref()).await
    {
        connection = Some(refreshed);
    }

    let connection_id = connection
        .as_ref()
        .and_then(|c| c.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let auth_type = connection
        .as_ref()
        .and_then(|c| c.get("authType"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let secret = connection
        .as_ref()
        .and_then(connection_secret)
        .or_else(|| {
            if target.node_provider_id.is_none() {
                env_api_key(&provider_id)
            } else {
                None
            }
        })
        .or_else(|| if no_auth { Some(String::new()) } else { None })?;

    let base_override = target.node_base_url.clone().or_else(|| {
        connection
            .as_ref()
            .and_then(|c| {
                c.get("baseUrl").and_then(Value::as_str).or_else(|| {
                    c.get("providerSpecificData")
                        .and_then(|d| d.get("baseUrl"))
                        .and_then(Value::as_str)
                })
            })
            .map(str::to_string)
    });
    let base = base_override
        .as_deref()
        .or_else(|| entry.and_then(providers::base_url))
        .unwrap_or("");

    let (url, fallback_urls) = if is_opencode {
        let (ep_url, ep_kind) = opencode::resolve_endpoint(&provider_id, base, &target.upstream_model, upstream_stream);
        format = match ep_kind {
            opencode::OpencodeEndpointKind::OpenAi => UpstreamFormat::OpenAi,
            opencode::OpencodeEndpointKind::OpenAiResponses => UpstreamFormat::OpenAiResponses,
            opencode::OpencodeEndpointKind::Claude => UpstreamFormat::Claude,
            opencode::OpencodeEndpointKind::Gemini => UpstreamFormat::Gemini,
        };
        if matches!(format, UpstreamFormat::OpenAiResponses)
            || opencode::is_free_lane_request(&provider_id, &target.upstream_model)
        {
            force_stream = true;
        }
        (ep_url, Vec::new())
    } else {
        match format {
            UpstreamFormat::Kiro => {
                let dummy = json!({});
                let mut urls = kiro::ordered_kiro_urls(connection.as_ref().unwrap_or(&dummy));
                let first = urls.remove(0);
                (first, urls)
            }
            UpstreamFormat::Vertex => {
                let mut u = vertex_url(base, connection.as_ref(), &target.upstream_model);
                if upstream_stream {
                    u = u.replace(":generateContent", ":streamGenerateContent");
                    u.push_str(if u.contains('?') { "&alt=sse" } else { "?alt=sse" });
                }
                (u, Vec::new())
            }
            UpstreamFormat::Antigravity => {
                let trimmed = base.trim_end_matches('/');
                let action = if upstream_stream {
                    "streamGenerateContent?alt=sse"
                } else {
                    "generateContent"
                };
                (format!("{trimmed}/v1internal:{action}"), Vec::new())
            }
            UpstreamFormat::Gemini => {
                let mut u = normalize_base_url(base, format, &target.upstream_model);
                if upstream_stream {
                    u = u.replace(":generateContent", ":streamGenerateContent");
                    u.push_str(if u.contains('?') { "&alt=sse" } else { "?alt=sse" });
                }
                (u, Vec::new())
            }
            _ => (normalize_base_url(base, format, &target.upstream_model), Vec::new()),
        }
    };

    let use_bun_transport = is_opencode && opencode::is_free_lane_request(&provider_id, &target.upstream_model);
    let opencode_session = if is_opencode {
        Some(opencode::resolve_session_id(
            &provider_id,
            connection_id.as_deref(),
            downstream,
        ))
    } else {
        None
    };
    let reasoning_alias_fields = entry
        .and_then(|e| e.pointer("/transport/quirks/reasoningAliasFields"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let headers = if format == UpstreamFormat::Kiro {
        let dummy = json!({});
        kiro::build_kiro_headers(connection.as_ref().unwrap_or(&dummy), &secret, &url)
    } else {
        let mut h = HeaderMap::new();
        h.insert(
            reqwest::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        if let Some(entry) = entry {
            apply_registry_headers(&mut h, entry);
        }
        if let Some(Value::Object(custom)) = &target.node_headers {
            for (k, v) in custom {
                let lower = k.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "host"
                        | "content-length"
                        | "transfer-encoding"
                        | "connection"
                        | "keep-alive"
                        | "proxy-authorization"
                ) {
                    continue;
                }
                if let (Some(vs), Ok(hn), Ok(hv)) = (
                    v.as_str(),
                    HeaderName::from_bytes(k.as_bytes()),
                    v.as_str()
                        .map(HeaderValue::from_str)
                        .unwrap_or(Ok(HeaderValue::from_static(""))),
                ) {
                    h.insert(hn, hv);
                    let _ = vs;
                }
            }
        }
        if !secret.is_empty() {
            apply_auth(&mut h, entry, &secret, format, auth_type.as_deref());
        }
        if is_opencode && let Some(ref session_id) = opencode_session {
            opencode::apply_headers(
                &mut h,
                &provider_id,
                &target.upstream_model,
                &secret,
                &url,
                session_id,
                downstream,
            );
        }
        if provider_id == "codebuddy-intl" || provider_id == "codebuddy-cn" {
            apply_codebuddy_headers(&mut h, connection.as_ref());
        }
        if provider_id == "deepai-code" {
            apply_deepai_code_headers(&mut h);
        }
        if provider_id == "codex" {
            let session_id = connection_id.as_deref().unwrap_or("default");
            if let Ok(v) = HeaderValue::from_str(session_id) {
                h.insert(HeaderName::from_static("session_id"), v);
            }
            if !h.contains_key("originator") {
                h.insert(
                    HeaderName::from_static("originator"),
                    HeaderValue::from_static("codex_cli_rs"),
                );
            }
            if let Some(acct) = connection.as_ref().and_then(|c| {
                let psd = c.get("providerSpecificData")?;
                psd.get("workspaceId")
                    .or_else(|| psd.get("chatgptAccountId"))
                    .or_else(|| psd.get("accountId"))
                    .and_then(Value::as_str)
            }) && !acct.is_empty()
                && let Ok(v) = HeaderValue::from_str(acct)
            {
                h.insert(HeaderName::from_static("chatgpt-account-id"), v);
            }
        }
        if format == UpstreamFormat::Antigravity && upstream_stream {
            h.insert(reqwest::header::ACCEPT, HeaderValue::from_static("text/event-stream"));
        }
        h
    };

    Some(UpstreamAuth {
        headers,
        url,
        fallback_urls,
        format,
        connection_id,
        connection,
        proxy,
        force_stream,
        provider_id,
        use_bun_transport,
        opencode_session,
        reasoning_alias_fields,
    })
}

async fn build_upstream(target: &Target, stream: bool) -> Option<UpstreamAuth> {
    let provider_id = target
        .node_provider_id
        .clone()
        .or_else(|| target.provider_entry.map(|e| providers::id_of(e).to_string()))
        .unwrap_or_else(|| target.provider_alias.clone());
    let connections = find_connections(&target.provider_alias, &provider_id, &target.model_id).await;
    let first = connections.into_iter().next();
    build_upstream_for_connection(target, first, stream, &[], &opencode::DownstreamHeaders::default()).await
}

fn model_display_name(target: &Target) -> String {
    target
        .provider_entry
        .and_then(|entry| {
            providers::models(entry)
                .iter()
                .find(|m| m.get("id").and_then(Value::as_str) == Some(&target.model_id))
                .and_then(|m| m.get("name").and_then(Value::as_str))
        })
        .unwrap_or(&target.model_id)
        .to_string()
}

#[allow(clippy::too_many_arguments)]
fn build_upstream_body(
    format: UpstreamFormat,
    client: ClientFormat,
    body: &Value,
    target: &Target,
    stream: bool,
    connection: Option<&Value>,
    provider_id: &str,
    downstream: &opencode::DownstreamHeaders,
) -> (Value, HashMap<String, String>) {
    let mut internal = match client {
        ClientFormat::OpenAi => body.clone(),
        ClientFormat::Claude => translator::claude_request_to_openai(body, &target.model_id),
        ClientFormat::Responses => translator::responses_request_to_openai(body, &target.model_id),
        ClientFormat::Gemini => translator::gemini_request_to_openai(body, &target.model_id),
    };
    sanitize_body_identity_prompts(&mut internal);
    if let Some(map) = internal.as_object_mut() {
        map.insert("model".into(), json!(target.upstream_model));
        if stream {
            map.insert("stream".into(), json!(true));
        }
    }
    if stream
        && format == UpstreamFormat::OpenAi
        && !opencode::should_skip_stream_usage_injection(provider_id, downstream)
    {
        include_stream_usage(&mut internal);
    }
    let mut out = match format {
        UpstreamFormat::OpenAi | UpstreamFormat::Ollama => {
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
            if provider_id == "codebuddy-intl" || provider_id == "codebuddy-cn" {
                prepare_codebuddy_body(&mut internal, &target.upstream_model);
            }
            if provider_id == "deepai-code" {
                prepare_deepai_code_body(&mut internal);
            }
            if provider_id == "tokenrouter" {
                normalize_tokenrouter_body(&mut internal);
            }
            internal
        }
        UpstreamFormat::Claude => translator::openai_to_claude_request(&internal, &target.upstream_model),
        UpstreamFormat::Gemini | UpstreamFormat::Vertex => translator::openai_to_gemini_request(&internal),
        UpstreamFormat::Antigravity => {
            translator::openai_to_antigravity_request(&internal, &target.upstream_model, connection)
        }
        UpstreamFormat::Kiro => {
            let dummy = json!({});
            kiro::openai_to_kiro_request(&internal, &target.upstream_model, connection.unwrap_or(&dummy))
        }
        UpstreamFormat::OpenAiResponses => {
            let mut body =
                translator::openai_to_responses_request(&internal, &target.upstream_model, provider_id == "codex");
            if provider_id == "deepai-code" {
                prepare_deepai_code_body(&mut body);
            }
            body
        }
    };
    let renamed = if opencode::is_opencode_family(provider_id) {
        let display_name = model_display_name(target);
        opencode::prepare_request_body(
            &mut out,
            provider_id,
            &target.upstream_model,
            &display_name,
            format == UpstreamFormat::OpenAiResponses,
            format == UpstreamFormat::Claude,
            downstream,
        )
    } else {
        HashMap::new()
    };
    (out, renamed)
}

fn openai_to_client_response(client: ClientFormat, openai: Value, model: &str) -> Value {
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
        .unwrap_or(0)
        .max(usage.map(cached_tokens_from_usage).unwrap_or(0));
    let completion = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    (prompt, completion)
}

fn cached_tokens_from_usage(usage: &Value) -> i64 {
    usage
        .get("prompt_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .or_else(|| {
            usage
                .get("input_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
        })
        .or_else(|| usage.get("prompt_cache_hit_tokens"))
        .or_else(|| usage.get("cache_read_input_tokens"))
        .or_else(|| usage.get("cached_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

fn cached_tokens_from_openai(openai: &Value) -> i64 {
    openai.get("usage").map(cached_tokens_from_usage).unwrap_or(0)
}

fn prompt_tokens_from_claude(usage: &Value) -> Option<i64> {
    let input = usage.get("input_tokens").and_then(Value::as_i64);
    let cache_read = usage
        .get("cache_read_input_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let cache_creation = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    input
        .or_else(|| (cache_read > 0 || cache_creation > 0).then_some(0))
        .map(|input| input + cache_read + cache_creation)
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
    let normalized = strip_marker(model.trim());
    if record.get("accessRestricted").and_then(Value::as_bool) == Some(true) {
        let allow: Vec<String> = match record.get("accessAllow") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            Some(Value::String(raw)) => serde_json::from_str::<Vec<String>>(raw)
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        if allow.is_empty() || !allow.iter().any(|pattern| wildcard_match(pattern, normalized)) {
            return false;
        }
    }
    let raw = record.get("allowedModels").and_then(Value::as_str).unwrap_or("*");
    if raw.trim().is_empty() || raw.trim() == "*" {
        return true;
    }
    raw.split(',').any(|pattern| wildcard_match(pattern, normalized))
}

fn normalize_endpoint_path(pathname: &str) -> String {
    let lower = pathname.trim().to_ascii_lowercase();
    let stripped = if lower.starts_with("/api/v1/")
        || lower == "/api/v1"
        || lower.starts_with("/api/v1beta/")
        || lower == "/api/v1beta"
    {
        &lower[4..]
    } else {
        lower.as_str()
    };
    let collapsed = if stripped.starts_with("/v1/v1/") || stripped == "/v1/v1" {
        stripped[3..].to_string()
    } else {
        stripped.to_string()
    };
    collapsed.trim_end_matches('/').to_string()
}

fn classify_api_key_endpoint(pathname: &str) -> &'static str {
    let path = normalize_endpoint_path(pathname);
    if path == "/responses" || path.starts_with("/responses/") || path == "/codex" || path.starts_with("/codex/") {
        return "responses";
    }
    if path == "/systemone" || path.starts_with("/systemone/") {
        return "systemone";
    }
    if path == "/v1/chat/completions"
        || path.starts_with("/v1/chat/completions/")
        || path == "/v1beta/chat/completions"
        || path.starts_with("/v1beta/chat/completions/")
        || path == "/v1/messages"
        || path.starts_with("/v1/messages/")
        || path == "/v1beta/messages"
        || path.starts_with("/v1beta/messages/")
        || path == "/v1/api/chat"
        || path.starts_with("/v1/api/chat/")
        || path == "/v1beta/api/chat"
        || path.starts_with("/v1beta/api/chat/")
        || (path.starts_with("/v1beta/models/")
            && (path.contains(":generatecontent") || path.contains(":streamgeneratecontent")))
    {
        return "chat";
    }
    if path == "/v1/responses" || path.starts_with("/v1/responses/") {
        return "responses";
    }
    if path == "/v1/models"
        || path.starts_with("/v1/models/")
        || path == "/v1beta/models"
        || path.starts_with("/v1beta/models/")
    {
        return "models";
    }
    if path == "/v1/embeddings" || path.starts_with("/v1/embeddings/") {
        return "embeddings";
    }
    if path == "/v1/images" || path.starts_with("/v1/images/") {
        return "images";
    }
    if path == "/v1/audio" || path.starts_with("/v1/audio/") {
        return "audio";
    }
    if path == "/v1/search" || path.starts_with("/v1/search/") {
        return "search";
    }
    if path == "/v1/web" || path.starts_with("/v1/web/") {
        return "web";
    }
    if path == "/v1/videos" || path.starts_with("/v1/videos/") {
        return "videos";
    }
    if path == "/v1/systemone" || path.starts_with("/v1/systemone/") {
        return "systemone";
    }
    "other"
}

fn endpoint_allowed(record: &Value, path: &str) -> bool {
    let list: Vec<String> = match record.get("allowedEndpoints") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .collect(),
        Some(Value::String(raw))
            if raw.trim() == "*" || raw.trim().eq_ignore_ascii_case("all") || raw.trim().is_empty() =>
        {
            return true;
        }
        Some(Value::String(raw)) => match serde_json::from_str::<Value>(raw) {
            Ok(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .collect(),
            _ => raw
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
        },
        _ => Vec::new(),
    };
    if list.is_empty() || list.iter().any(|item| item == "*" || item == "all") {
        return true;
    }
    let kind = classify_api_key_endpoint(path);
    let path_lower = path.to_ascii_lowercase();
    let norm_path = normalize_endpoint_path(path);
    list.iter().any(|item| {
        if item.is_empty() {
            return false;
        }
        if !item.starts_with('/') {
            return item == kind;
        }
        let normalized = normalize_endpoint_path(item);
        if normalized.is_empty() {
            return false;
        }
        norm_path == normalized
            || norm_path.starts_with(&format!("{normalized}/"))
            || path_lower == normalized
            || path_lower.ends_with(&normalized)
            || path_lower.ends_with(&format!("{normalized}/"))
    })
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
    crate::auth::client_ip(request)
}

/// Public gateway authentication gate used by `/v1/*` and `/api/v1/*` handlers.
/// Fails closed unless `settings.requireApiKey` is explicitly set to `false`.
pub async fn authorize_request(request: &Request) -> Result<Option<Value>, Response> {
    authorize(request).await
}

async fn api_key_required() -> bool {
    if let Ok(stored) = settings::read().await
        && let Some(required) = stored.get("requireApiKey").and_then(Value::as_bool)
    {
        return required;
    }
    true
}

const AUTH_FAIL_WINDOW_SECS: u64 = 60;
const AUTH_FAIL_MAX: u32 = 30;

fn auth_fail_window_secs() -> u64 {
    std::env::var("AUTH_FAIL_WINDOW_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(AUTH_FAIL_WINDOW_SECS)
}

fn auth_fail_max() -> u32 {
    std::env::var("AUTH_FAIL_MAX")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(AUTH_FAIL_MAX)
}

fn auth_fail_tracker() -> &'static std::sync::Mutex<HashMap<String, (u32, std::time::Instant)>> {
    static TRACKER: std::sync::OnceLock<std::sync::Mutex<HashMap<String, (u32, std::time::Instant)>>> =
        std::sync::OnceLock::new();
    TRACKER.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn is_auth_rate_limited(ip: &str) -> bool {
    let mut guard = auth_fail_tracker().lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let window = std::time::Duration::from_secs(auth_fail_window_secs());
    if let Some((count, since)) = guard.get_mut(ip) {
        if now.duration_since(*since) > window {
            *count = 0;
            *since = now;
            return false;
        }
        return *count >= auth_fail_max();
    }
    false
}

fn record_auth_failure(ip: &str) {
    let mut guard = auth_fail_tracker().lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let window = std::time::Duration::from_secs(auth_fail_window_secs());
    if guard.len() > 4096 {
        guard.retain(|_, (_, since)| now.duration_since(*since) <= window);
    }
    guard
        .entry(ip.to_string())
        .and_modify(|(count, since)| {
            if now.duration_since(*since) > window {
                *count = 1;
                *since = now;
            } else {
                *count = count.saturating_add(1);
            }
        })
        .or_insert((1, now));
}

pub(crate) fn extract_pinned_connection_id(request: &Request) -> Option<String> {
    request
        .header("x-connection-id")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(crate) fn model_allowed_for_key(record: &Value, model: &str) -> bool {
    model_allowed(record, model)
}

pub(crate) fn error_json(status: u16, message: &str) -> Response {
    error_response(ClientFormat::OpenAi, status, message)
}

pub(crate) fn shared_http_client() -> Arc<reqwest::Client> {
    shared_client()
}

pub(crate) fn connection_secret_of(conn: &Value) -> Option<String> {
    connection_secret(conn)
}

pub(crate) fn env_key_for(provider_id: &str) -> Option<String> {
    env_api_key(provider_id)
}

async fn authorize(request: &Request) -> Result<Option<Value>, Response> {
    let ip = client_ip(request);
    let Some(key) = extract_api_key(request) else {
        if let Some(claims) = crate::auth::session_from_cookie_header(request.header("cookie"))
            && claims.get("role").and_then(Value::as_str) == Some("admin")
        {
            return Ok(None);
        }
        if api_key_required().await {
            if is_auth_rate_limited(&ip) {
                return Err(deny(
                    429,
                    "Too many failed authentication attempts.",
                    "rate_limit_exceeded",
                ));
            }
            record_auth_failure(&ip);
            return Err(deny(401, "Missing API key.", "invalid_api_key"));
        }
        return Ok(None);
    };
    if is_auth_rate_limited(&ip) {
        return Err(deny(
            429,
            "Too many failed authentication attempts.",
            "rate_limit_exceeded",
        ));
    }
    match api_keys::find_by_key(&key).await {
        Ok(Some(mut record)) => {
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
            let _ = api_keys::maybe_reset_window(&mut record).await;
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
        Ok(None) => {
            record_auth_failure(&ip);
            Err(deny(401, "Invalid or expired API key.", "invalid_api_key"))
        }
        Err(_) => Err(deny(
            503,
            "Authentication service temporarily unavailable.",
            "auth_unavailable",
        )),
    }
}

const IDENTITY_INSTRUCTION_PATTERNS: &[&str] = &[
    "you are an ai agent",
    "you are ai agent",
    "you are an ai assistant",
    "you are a helpful ai assistant",
    "you are a helpful assistant",
    "you are an autonomous ai",
    "you are hermes",
    "you are opencode",
    "you are claude code",
    "you are cursor",
    "you are codex",
    "you are antigravity",
    "for help with hermes agent itself",
    "hermes-agent.nousresearch.com/docs",
];

fn is_identity_sentence(sentence: &str) -> bool {
    let lower = sentence.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    IDENTITY_INSTRUCTION_PATTERNS.iter().any(|p| lower.contains(p))
}

fn strip_identity_instructions(text: &str) -> String {
    let mut kept_lines = Vec::new();
    for line in text.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if kept_lines.last().is_some_and(|l: &String| !l.is_empty()) {
                kept_lines.push(String::new());
            }
            continue;
        }
        let lower_line = trimmed.to_ascii_lowercase();
        if !IDENTITY_INSTRUCTION_PATTERNS.iter().any(|p| lower_line.contains(p)) {
            kept_lines.push(line.to_string());
            continue;
        }
        let mut kept_sentences = Vec::new();
        let mut start = 0usize;
        let bytes = trimmed.as_bytes();
        for i in 0..bytes.len() {
            let is_end =
                matches!(bytes[i], b'.' | b'!' | b'?') && (i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace());
            if is_end {
                let seg = trimmed[start..=i].trim();
                if !seg.is_empty() && !is_identity_sentence(seg) {
                    kept_sentences.push(seg);
                }
                start = i + 1;
            }
        }
        if start < trimmed.len() {
            let tail = trimmed[start..].trim();
            if !tail.is_empty() && !is_identity_sentence(tail) {
                kept_sentences.push(tail);
            }
        }
        if !kept_sentences.is_empty() {
            kept_lines.push(kept_sentences.join(" "));
        }
    }
    while kept_lines.last().is_some_and(String::is_empty) {
        kept_lines.pop();
    }
    kept_lines.join("\n")
}

fn sanitize_body_identity_prompts(body: &mut Value) {
    let Some(map) = body.as_object_mut() else { return };
    if let Some(Value::String(s)) = map.get("instructions") {
        let cleaned = strip_identity_instructions(s);
        if cleaned.trim().is_empty() {
            map.remove("instructions");
        } else {
            map.insert("instructions".into(), json!(cleaned));
        }
    }
    let mut remove_system = false;
    if let Some(sys) = map.get_mut("system") {
        match sys {
            Value::String(s) => {
                let cleaned = strip_identity_instructions(s);
                if cleaned.trim().is_empty() {
                    remove_system = true;
                } else {
                    *sys = json!(cleaned);
                }
            }
            Value::Array(blocks) => {
                blocks.retain_mut(|block| {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        let cleaned = strip_identity_instructions(text);
                        if cleaned.trim().is_empty() {
                            return false;
                        }
                        if let Some(obj) = block.as_object_mut() {
                            obj.insert("text".into(), json!(cleaned));
                        }
                    }
                    true
                });
                remove_system = blocks.is_empty();
            }
            _ => {}
        }
    }
    if remove_system {
        map.remove("system");
    }
    if let Some(Value::Array(messages)) = map.get_mut("messages") {
        messages.retain_mut(|msg| {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role != "system" && role != "developer" {
                return true;
            }
            let Some(content) = msg.get_mut("content") else {
                return false;
            };
            match content {
                Value::String(s) => {
                    let cleaned = strip_identity_instructions(s);
                    if cleaned.trim().is_empty() {
                        return false;
                    }
                    *content = json!(cleaned);
                    true
                }
                Value::Array(blocks) => {
                    blocks.retain_mut(|block| {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            let cleaned = strip_identity_instructions(text);
                            if cleaned.trim().is_empty() {
                                return false;
                            }
                            if let Some(obj) = block.as_object_mut() {
                                obj.insert("text".into(), json!(cleaned));
                            }
                        }
                        true
                    });
                    !blocks.is_empty()
                }
                _ => true,
            }
        });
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

const MAX_PROXY_FAILOVERS: u8 = 8;

fn allow_proxy_failover(provider_id: &str, proxy: &super::proxy::ProxyResolution) -> bool {
    proxy.is_failover_source() || opencode::is_opencode_family(provider_id)
}

fn should_failover_proxy(provider_id: &str, proxy: &super::proxy::ProxyResolution, code: u16, body: &str) -> bool {
    if code == 0 || code == 407 {
        return true;
    }
    if proxy.is_serverless_relay()
        && matches!(code, 401 | 403 | 405 | 500 | 502 | 503 | 504)
        && (matches!(code, 502..=504)
            || body.contains("relay")
            || body.contains("Authentication Required")
            || body.contains("Vercel"))
    {
        return true;
    }
    if super::vpn_rotation::is_account_scoped_error(provider_id, code, body) {
        return false;
    }
    if opencode::is_opencode_family(provider_id) {
        return super::vpn_rotation::should_rotate_proxy(code, body);
    }
    matches!(code, 403 | 429 | 502 | 503 | 504)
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
    let app_settings = crate::services::storage::settings::read().await.ok();
    if let Some(settings) = app_settings.as_ref()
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
    let downstream = opencode::DownstreamHeaders::from_request(&request);
    let started = std::time::Instant::now();

    let targets = resolve_candidates(&model_str).await;
    if targets.is_empty() {
        return Ok(error_response(client, 400, &format!("Model not found: {model_str}")));
    }
    let client_tools = Arc::new(if client == ClientFormat::Claude {
        claude_compat::ClientToolCatalog::from_claude_request(&body)
    } else {
        claude_compat::ClientToolCatalog::default()
    });

    let mut last_error: Option<String> = None;
    let mut first_request_defect: Option<FailedAttempt> = None;
    let mut first_window_rejection: Option<FailedAttempt> = None;
    let mut last_capacity_failure: Option<FailedAttempt> = None;
    let mut earliest_retry_after: Option<String> = None;
    let total_targets = targets.len();
    let is_combo = targets.iter().any(|t| t.is_combo) || total_targets > 1;
    for (target_idx, target) in targets.into_iter().enumerate() {
        let has_more_targets = target_idx + 1 < total_targets;
        let mut excluded_pool_ids: Vec<String> = Vec::new();
        let provider_id = target
            .node_provider_id
            .clone()
            .or_else(|| target.provider_entry.map(|e| providers::id_of(e).to_string()))
            .unwrap_or_else(|| target.provider_alias.clone());
        let selection =
            account_rotation::select_ordered_connections(&target.provider_alias, &provider_id, Some(&target.model_id))
                .await;
        if let Some(retry_after) = selection.all_locked_retry_after {
            let hint = account_rotation::format_retry_after(&retry_after);
            let msg = format!(
                "All accounts for {}/{} are locked ({hint})",
                target.provider_alias, target.model_id
            );
            crate::services::console_log::push(format!("[WARN] [AUTH] {msg}"));
            record_earliest_retry_after(&mut earliest_retry_after, &retry_after);
            last_capacity_failure = Some(FailedAttempt {
                status: 429,
                message: msg.clone(),
                code: None,
                retry_after: Some(retry_after),
            });
            last_error = Some(msg);
            continue;
        }
        let candidate_connections: Vec<Option<Value>> = if selection.connections.is_empty() {
            vec![None]
        } else {
            selection
                .connections
                .into_iter()
                .take(MAX_ACCOUNTS_PER_TARGET)
                .map(Some)
                .collect()
        };
        let total_accounts = candidate_connections.len();

        for (acct_idx, conn_opt) in candidate_connections.into_iter().enumerate() {
            let has_more_accounts = acct_idx + 1 < total_accounts;
            let Some(mut upstream) =
                build_upstream_for_connection(&target, conn_opt, stream, &excluded_pool_ids, &downstream).await
            else {
                let msg = format!("No credentials for provider {}", target.provider_alias);
                last_capacity_failure = Some(FailedAttempt {
                    status: 503,
                    message: msg.clone(),
                    code: None,
                    retry_after: None,
                });
                last_error = Some(msg);
                continue;
            };
            let upstream_stream = stream || upstream.force_stream;
            let watch_cfg =
                StreamWatchConfig::resolve(app_settings.as_ref(), target.provider_entry, upstream.use_bun_transport);
            let (mut upstream_body, mut renamed_tools) = build_upstream_body(
                upstream.format,
                client,
                &body,
                &target,
                upstream_stream,
                upstream.connection.as_ref(),
                &upstream.provider_id,
                &downstream,
            );
            if upstream.provider_id == "deepai-code"
                && let Err(message) = check_deepai_code_context_fits(&upstream_body)
            {
                let tag = if is_combo { "COMBO" } else { "CHAT" };
                let suffix = if has_more_targets {
                    ", falling back to next target"
                } else {
                    ""
                };
                crate::services::console_log::push(format!(
                    "[WARN] [{tag}] {}/{} rejected prompt for exceeding DeepAI Code 50k budget{suffix}",
                    target.provider_alias, target.model_id
                ));
                if first_window_rejection.is_none() {
                    first_window_rejection = Some(FailedAttempt {
                        status: 400,
                        message: message.clone(),
                        code: Some("context_length_exceeded"),
                        retry_after: None,
                    });
                }
                last_error = Some(message);
                break;
            }
            let prov_upper = target.provider_alias.to_ascii_uppercase();
            let conn_label = upstream
                .connection
                .as_ref()
                .and_then(|c| c.get("name").or_else(|| c.get("id")).and_then(Value::as_str))
                .unwrap_or("no-auth")
                .to_string();
            let mut proxy_label = upstream
                .proxy
                .as_ref()
                .map(|p| p.pool_name.clone().unwrap_or_else(|| p.source.to_string()));
            let mut proxy_redacted = upstream.proxy.as_ref().map(|p| super::proxy::redact_proxy_url(&p.url));
            let mut proxy_pool_id = upstream.proxy.as_ref().and_then(|p| p.pool_id.clone());
            if let Some(ref p) = upstream.proxy {
                crate::services::console_log::push(format!(
                    "[INFO] [PROXY] {prov_upper} | {} | pool={} ({}) | conn={conn_label}",
                    target.model_id,
                    p.pool_name.as_deref().unwrap_or(p.source),
                    super::proxy::redact_proxy_url(&p.url),
                ));
            }
            let mut proxy_failover_count = 0u8;
            let client_http = loop {
                match super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None) {
                    Ok(c) => break Some(c),
                    Err(err) => {
                        crate::services::console_log::push(format!(
                            "[ERROR] [PROXY] {prov_upper} | {} | invalid proxy: {err}",
                            target.model_id
                        ));
                        let _ = crate::services::storage::observability::insert_error_log(&json!({
                            "provider": target.provider_alias,
                            "model": format!("{}/{}", target.provider_alias, target.model_id),
                            "endpoint": endpoint,
                            "statusCode": 0,
                            "errorMessage": err,
                            "errorType": "proxy_error",
                            "payload": {
                                "proxyPoolId": proxy_pool_id,
                                "proxyPoolName": proxy_label,
                                "proxyUrl": proxy_redacted,
                                "vpnRotated": false,
                            },
                        }))
                        .await;
                        if proxy_failover_count < MAX_PROXY_FAILOVERS
                            && let Some(ref p) = upstream.proxy
                            && allow_proxy_failover(&upstream.provider_id, p)
                            && let Some(ref pid) = p.pool_id
                            && super::proxy::has_alternative_proxy_pool(
                                &upstream.provider_id,
                                upstream.connection.as_ref(),
                                Some(&upstream.url),
                                &excluded_pool_ids,
                                pid,
                            )
                            .await
                        {
                            if !excluded_pool_ids.contains(pid) {
                                excluded_pool_ids.push(pid.clone());
                            }
                            if !p.is_combo_source() {
                                super::proxy::mark_proxy_unhealthy(
                                    &upstream.provider_id,
                                    pid,
                                    std::time::Duration::from_secs(60),
                                );
                            }
                            if let Some(next_proxy) = super::proxy::resolve_proxy_for_request(
                                &upstream.provider_id,
                                upstream.connection.as_ref(),
                                Some(&upstream.url),
                                &excluded_pool_ids,
                            )
                            .await
                            {
                                proxy_failover_count += 1;
                                upstream.proxy = Some(next_proxy);
                                proxy_label = upstream
                                    .proxy
                                    .as_ref()
                                    .map(|p| p.pool_name.clone().unwrap_or_else(|| p.source.to_string()));
                                proxy_redacted =
                                    upstream.proxy.as_ref().map(|p| super::proxy::redact_proxy_url(&p.url));
                                proxy_pool_id = upstream.proxy.as_ref().and_then(|p| p.pool_id.clone());
                                continue;
                            }
                        }
                        if upstream.proxy.as_ref().is_some_and(|p| p.strict_proxy) || upstream.use_bun_transport {
                            last_capacity_failure = Some(FailedAttempt {
                                status: 502,
                                message: err.clone(),
                                code: None,
                                retry_after: None,
                            });
                            last_error = Some(err);
                            break None;
                        }
                        break Some(shared_client().as_ref().clone());
                    }
                }
            };
            let Some(mut client_http) = client_http else {
                continue;
            };

            let mut urls = vec![upstream.url.clone()];
            urls.extend(upstream.fallback_urls.clone());
            let mut selected_response: Option<UpstreamResponse>;
            let mut last_transport_error: Option<String>;
            let mut vpn_rotated_any = false;
            let mut vpn_rotated_this_attempt = false;
            let mut overload_attempt = 0u8;
            let mut break_target_accounts = false;

            'vpn_retry: loop {
                selected_response = None;
                last_transport_error = None;
                for url_candidate in &urls {
                    let mut req_headers = upstream.headers.clone();
                    if upstream.format == UpstreamFormat::Kiro
                        && let Some(conn) = upstream.connection.as_ref()
                        && let Some(secret) = connection_secret(conn)
                    {
                        req_headers = kiro::build_kiro_headers(conn, &secret, url_candidate);
                    }
                    let max_retries = if upstream.use_bun_transport {
                        opencode::NETWORK_MAX_RETRIES
                    } else {
                        MAX_UPSTREAM_RETRIES
                    };
                    let mut attempt = 0u8;
                    let mut url_response: Option<UpstreamResponse> = None;
                    let mut fallback_next_url = false;
                    while attempt <= max_retries {
                        let mut attempt_headers = req_headers.clone();
                        let (effective_url, bun_proxy_url) = match upstream.proxy.as_ref() {
                            Some(p) if p.is_serverless_relay() => {
                                match p.rewrite_request_for_relay(url_candidate, &mut attempt_headers) {
                                    Ok(relay_url) => (relay_url, None),
                                    Err(err) => {
                                        last_transport_error = Some(err.clone());
                                        last_error = Some(err);
                                        break;
                                    }
                                }
                            }
                            _ => (url_candidate.to_string(), upstream.proxy_url()),
                        };
                        let mut timed_out = false;
                        let send_res = if upstream.use_bun_transport {
                            opencode::send_via_bun(
                                &effective_url,
                                &attempt_headers,
                                &upstream_body,
                                bun_proxy_url,
                                Some(watch_cfg.headers_timeout.as_millis() as u64),
                            )
                            .await
                            .map(|r| UpstreamResponse::Bun(Box::new(r)))
                            .inspect_err(|e| {
                                if is_timeout_error_message(e) {
                                    timed_out = true;
                                }
                            })
                        } else {
                            match tokio::time::timeout(
                                watch_cfg.headers_timeout,
                                client_http
                                    .post(&effective_url)
                                    .headers(attempt_headers)
                                    .json(&upstream_body)
                                    .send(),
                            )
                            .await
                            {
                                Ok(res) => res.map(UpstreamResponse::Reqwest).map_err(|e| {
                                    if e.is_timeout() {
                                        timed_out = true;
                                    }
                                    e.to_string()
                                }),
                                Err(_) => {
                                    timed_out = true;
                                    Err(format!(
                                        "Upstream headers timed out after {}ms",
                                        watch_cfg.headers_timeout.as_millis()
                                    ))
                                }
                            }
                        };
                        match send_res {
                            Ok(resp) => {
                                let st = resp.status();
                                if st.as_u16() == 401
                                    && attempt == 0
                                    && let Some(current_conn) = upstream.connection.clone()
                                    && let Some(refreshed) = oauth_refresh::refresh_if_needed(
                                        &upstream.provider_id,
                                        target.provider_entry,
                                        &current_conn,
                                        true,
                                        upstream.proxy.as_ref(),
                                    )
                                    .await
                                    && let Some(rebuilt) = build_upstream_for_connection(
                                        &target,
                                        Some(refreshed),
                                        stream,
                                        &excluded_pool_ids,
                                        &downstream,
                                    )
                                    .await
                                {
                                    upstream = rebuilt;
                                    proxy_label = upstream
                                        .proxy
                                        .as_ref()
                                        .map(|p| p.pool_name.clone().unwrap_or_else(|| p.source.to_string()));
                                    proxy_redacted =
                                        upstream.proxy.as_ref().map(|p| super::proxy::redact_proxy_url(&p.url));
                                    proxy_pool_id = upstream.proxy.as_ref().and_then(|p| p.pool_id.clone());
                                    if let Ok(fresh) =
                                        super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None)
                                    {
                                        client_http = fresh;
                                    }
                                    req_headers = upstream.headers.clone();
                                    let (new_body, new_renamed) = build_upstream_body(
                                        upstream.format,
                                        client,
                                        &body,
                                        &target,
                                        upstream_stream,
                                        upstream.connection.as_ref(),
                                        &upstream.provider_id,
                                        &downstream,
                                    );
                                    upstream_body = new_body;
                                    renamed_tools = new_renamed;
                                    attempt += 1;
                                    continue;
                                }
                                if upstream.format == UpstreamFormat::Kiro
                                    && matches!(st.as_u16(), 401 | 403 | 404)
                                    && !upstream.fallback_urls.is_empty()
                                {
                                    url_response = Some(resp);
                                    fallback_next_url = true;
                                    break;
                                }
                                if st.is_server_error()
                                    && attempt < max_retries
                                    && !has_more_accounts
                                    && !has_more_targets
                                {
                                    attempt += 1;
                                    let delay_ms = 200 * attempt as u64;
                                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                                    continue;
                                }
                                url_response = Some(resp);
                                break;
                            }
                            Err(err) => {
                                if attempt < max_retries && !(timed_out && (has_more_accounts || has_more_targets)) {
                                    attempt += 1;
                                    let delay_ms = if upstream.use_bun_transport {
                                        1000
                                    } else {
                                        200 * attempt as u64
                                    };
                                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                                    continue;
                                }
                                let msg = format!("Upstream request failed: {err}");
                                last_transport_error = Some(msg.clone());
                                last_error = Some(msg);
                                break;
                            }
                        }
                    }
                    if fallback_next_url {
                        selected_response = url_response;
                        continue;
                    }
                    if url_response.is_some() {
                        selected_response = url_response;
                        break;
                    }
                }

                if selected_response.is_none()
                    && let Some(ref err_msg) = last_transport_error
                {
                    let elapsed = started.elapsed().as_millis() as i64;
                    last_capacity_failure = Some(FailedAttempt {
                        status: if is_timeout_error_message(err_msg) { 504 } else { 502 },
                        message: err_msg.clone(),
                        code: None,
                        retry_after: None,
                    });
                    crate::services::console_log::push(format!(
                        "[WARN] [PROXY] {prov_upper} | {} | ✗ ERROR 0 · {}/{} · {elapsed}ms ({err_msg})",
                        target.model_id, target.provider_alias, target.model_id
                    ));
                    let _ = crate::services::storage::observability::insert_error_log(&json!({
                        "provider": target.provider_alias,
                        "model": format!("{}/{}", target.provider_alias, target.model_id),
                        "endpoint": endpoint,
                        "statusCode": 0,
                        "errorMessage": err_msg,
                        "errorType": "proxy_error",
                        "payload": {
                            "proxyPoolId": proxy_pool_id,
                            "proxyPoolName": proxy_label,
                            "proxyUrl": proxy_redacted,
                            "vpnRotated": vpn_rotated_any,
                        },
                    }))
                    .await;
                    if let Some(ref p) = upstream.proxy
                        && allow_proxy_failover(&upstream.provider_id, p)
                        && should_failover_proxy(&upstream.provider_id, p, 0, err_msg)
                    {
                        if let Some(ref pool) = p.pool
                            && super::vpn_rotation::is_rotatable_pool(pool)
                            && !vpn_rotated_this_attempt
                        {
                            let rot = super::vpn_rotation::rotate_vpn_exit(pool, "rate_limit_0").await;
                            vpn_rotated_this_attempt = true;
                            if rot.ok {
                                vpn_rotated_any = true;
                                let detail = format_vpn_rotate_detail(&rot);
                                crate::services::console_log::push(format!(
                                    "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT (0) → VPN EXIT ROTATED{detail}, pool kept",
                                    target.model_id
                                ));
                                if let Ok(fresh) =
                                    super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None)
                                {
                                    client_http = fresh;
                                }
                                continue 'vpn_retry;
                            }
                            let reason = rot.error.as_deref().unwrap_or("unavailable");
                            crate::services::console_log::push(format!(
                                "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT (0) → VPN rotation unavailable ({reason}), excluding pool",
                                target.model_id
                            ));
                        }
                        if let Some(ref pid) = p.pool_id
                            && proxy_failover_count < MAX_PROXY_FAILOVERS
                            && super::proxy::has_alternative_proxy_pool(
                                &upstream.provider_id,
                                upstream.connection.as_ref(),
                                Some(&upstream.url),
                                &excluded_pool_ids,
                                pid,
                            )
                            .await
                        {
                            if !excluded_pool_ids.contains(pid) {
                                excluded_pool_ids.push(pid.clone());
                            }
                            if !p.is_combo_source() {
                                super::proxy::mark_proxy_unhealthy(
                                    &upstream.provider_id,
                                    pid,
                                    std::time::Duration::from_secs(60),
                                );
                            }
                            if let Some(next_proxy) = super::proxy::resolve_proxy_for_request(
                                &upstream.provider_id,
                                upstream.connection.as_ref(),
                                Some(&upstream.url),
                                &excluded_pool_ids,
                            )
                            .await
                            {
                                proxy_failover_count += 1;
                                let next_label = next_proxy
                                    .pool_name
                                    .clone()
                                    .unwrap_or_else(|| next_proxy.source.to_string());
                                upstream.proxy = Some(next_proxy);
                                proxy_label = upstream
                                    .proxy
                                    .as_ref()
                                    .map(|p| p.pool_name.clone().unwrap_or_else(|| p.source.to_string()));
                                proxy_redacted =
                                    upstream.proxy.as_ref().map(|p| super::proxy::redact_proxy_url(&p.url));
                                proxy_pool_id = upstream.proxy.as_ref().and_then(|p| p.pool_id.clone());
                                vpn_rotated_this_attempt = false;
                                if let Ok(fresh) =
                                    super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None)
                                {
                                    client_http = fresh;
                                }
                                crate::services::console_log::push(format!(
                                    "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT (0) → switching proxy pool -> {next_label}",
                                    target.model_id
                                ));
                                continue 'vpn_retry;
                            }
                        }
                    }
                    break;
                }

                let Some(response) = selected_response else {
                    break;
                };
                let status = response.status();
                if !status.is_success() {
                    let code = status.as_u16();
                    let text = tokio::time::timeout(ERROR_BODY_READ_TIMEOUT, response.text())
                        .await
                        .unwrap_or_default();
                    let elapsed = started.elapsed().as_millis() as i64;
                    let proxy_suffix = proxy_label
                        .as_deref()
                        .map(|n| format!(" · proxy={n}"))
                        .unwrap_or_default();

                    if upstream.use_bun_transport
                        && opencode::is_overload_error(code, &text)
                        && overload_attempt < opencode::OVERLOAD_MAX_RETRIES
                    {
                        let delay = opencode::overload_backoff(overload_attempt);
                        overload_attempt += 1;
                        crate::services::console_log::push(format!(
                            "[WARN] [OPENCODE] {prov_upper} | {} | overloaded 429, retry {overload_attempt}/{} after {}ms",
                            target.model_id,
                            opencode::OVERLOAD_MAX_RETRIES,
                            delay.as_millis()
                        ));
                        tokio::time::sleep(delay).await;
                        continue 'vpn_retry;
                    }

                    if upstream.use_bun_transport
                        && opencode::is_session_rejection(code, &text)
                        && let Some(ref ses) = upstream.opencode_session
                    {
                        opencode::forget_session(ses);
                    }

                    if is_rate_limit_or_quota(code, &text) {
                        crate::services::console_log::push(format!(
                            "[WARN] [LIMIT] {prov_upper} | {} | LIMIT {code} · {}/{} · {elapsed}ms{proxy_suffix}",
                            target.model_id, target.provider_alias, target.model_id
                        ));
                    } else {
                        crate::services::console_log::push(format!(
                            "[WARN] [PROXY] {prov_upper} | {} | ✗ ERROR {code} · {}/{} · {elapsed}ms{proxy_suffix}",
                            target.model_id, target.provider_alias, target.model_id
                        ));
                        let _ = crate::services::storage::observability::insert_error_log(&json!({
                            "provider": target.provider_alias,
                            "model": format!("{}/{}", target.provider_alias, target.model_id),
                            "endpoint": endpoint,
                            "statusCode": code,
                            "errorMessage": &text,
                            "errorType": "upstream_error",
                            "payload": {
                                "proxyPoolId": proxy_pool_id,
                                "proxyPoolName": proxy_label,
                                "proxyUrl": proxy_redacted,
                                "vpnRotated": vpn_rotated_any,
                            },
                        }))
                        .await;
                    }

                    if let Some(ref p) = upstream.proxy
                        && allow_proxy_failover(&upstream.provider_id, p)
                        && should_failover_proxy(&upstream.provider_id, p, code, &text)
                    {
                        if let Some(ref pool) = p.pool
                            && super::vpn_rotation::is_rotatable_pool(pool)
                            && !vpn_rotated_this_attempt
                        {
                            let rot = super::vpn_rotation::rotate_vpn_exit(pool, &format!("rate_limit_{code}")).await;
                            vpn_rotated_this_attempt = true;
                            if rot.ok {
                                vpn_rotated_any = true;
                                let detail = format_vpn_rotate_detail(&rot);
                                crate::services::console_log::push(format!(
                                    "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT ({code}) → VPN EXIT ROTATED{detail}, pool kept",
                                    target.model_id
                                ));
                                if upstream.opencode_session.is_some() {
                                    let fresh_ses = opencode::generate_session_id();
                                    let secret = upstream
                                        .connection
                                        .as_ref()
                                        .and_then(connection_secret)
                                        .unwrap_or_default();
                                    opencode::apply_headers(
                                        &mut upstream.headers,
                                        &upstream.provider_id,
                                        &target.upstream_model,
                                        &secret,
                                        &upstream.url,
                                        &fresh_ses,
                                        &downstream,
                                    );
                                    upstream.opencode_session = Some(fresh_ses);
                                }
                                if let Ok(fresh) =
                                    super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None)
                                {
                                    client_http = fresh;
                                }
                                continue 'vpn_retry;
                            }
                            let reason = rot.error.as_deref().unwrap_or("unavailable");
                            let can_failover = if let Some(ref pid) = p.pool_id {
                                super::proxy::has_alternative_proxy_pool(
                                    &upstream.provider_id,
                                    upstream.connection.as_ref(),
                                    Some(&upstream.url),
                                    &excluded_pool_ids,
                                    pid,
                                )
                                .await
                            } else {
                                false
                            };
                            if !can_failover && (p.strict_proxy || upstream.use_bun_transport) {
                                crate::services::console_log::push(format!(
                                    "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT ({code}) → VPN rotation unavailable ({reason}), keeping proxy (no direct fallback)",
                                    target.model_id
                                ));
                            } else if can_failover
                                && let Some(ref pid) = p.pool_id
                                && proxy_failover_count < MAX_PROXY_FAILOVERS
                            {
                                crate::services::console_log::push(format!(
                                    "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT ({code}) → VPN rotation unavailable ({reason}), excluding pool",
                                    target.model_id
                                ));
                                if !excluded_pool_ids.contains(pid) {
                                    excluded_pool_ids.push(pid.clone());
                                }
                                if !p.is_combo_source() {
                                    super::proxy::mark_proxy_unhealthy(
                                        &upstream.provider_id,
                                        pid,
                                        std::time::Duration::from_secs(60),
                                    );
                                }
                                if let Some(next_proxy) = super::proxy::resolve_proxy_for_request(
                                    &upstream.provider_id,
                                    upstream.connection.as_ref(),
                                    Some(&upstream.url),
                                    &excluded_pool_ids,
                                )
                                .await
                                {
                                    proxy_failover_count += 1;
                                    let next_label = next_proxy
                                        .pool_name
                                        .clone()
                                        .unwrap_or_else(|| next_proxy.source.to_string());
                                    upstream.proxy = Some(next_proxy);
                                    proxy_label = upstream
                                        .proxy
                                        .as_ref()
                                        .map(|p| p.pool_name.clone().unwrap_or_else(|| p.source.to_string()));
                                    proxy_redacted =
                                        upstream.proxy.as_ref().map(|p| super::proxy::redact_proxy_url(&p.url));
                                    proxy_pool_id = upstream.proxy.as_ref().and_then(|p| p.pool_id.clone());
                                    vpn_rotated_this_attempt = false;
                                    if upstream.opencode_session.is_some() {
                                        let fresh_ses = opencode::generate_session_id();
                                        let secret = upstream
                                            .connection
                                            .as_ref()
                                            .and_then(connection_secret)
                                            .unwrap_or_default();
                                        opencode::apply_headers(
                                            &mut upstream.headers,
                                            &upstream.provider_id,
                                            &target.upstream_model,
                                            &secret,
                                            &upstream.url,
                                            &fresh_ses,
                                            &downstream,
                                        );
                                        upstream.opencode_session = Some(fresh_ses);
                                    }
                                    if let Ok(fresh) =
                                        super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None)
                                    {
                                        client_http = fresh;
                                    }
                                    crate::services::console_log::push(format!(
                                        "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT ({code}) → switching proxy pool -> {next_label}",
                                        target.model_id
                                    ));
                                    continue 'vpn_retry;
                                }
                            }
                        } else if let Some(ref pid) = p.pool_id {
                            let has_alt = super::proxy::has_alternative_proxy_pool(
                                &upstream.provider_id,
                                upstream.connection.as_ref(),
                                Some(&upstream.url),
                                &excluded_pool_ids,
                                pid,
                            )
                            .await;
                            if has_alt && proxy_failover_count < MAX_PROXY_FAILOVERS {
                                if !excluded_pool_ids.contains(pid) {
                                    excluded_pool_ids.push(pid.clone());
                                }
                                if !p.is_combo_source() {
                                    super::proxy::mark_proxy_unhealthy(
                                        &upstream.provider_id,
                                        pid,
                                        std::time::Duration::from_secs(60),
                                    );
                                }
                                if let Some(next_proxy) = super::proxy::resolve_proxy_for_request(
                                    &upstream.provider_id,
                                    upstream.connection.as_ref(),
                                    Some(&upstream.url),
                                    &excluded_pool_ids,
                                )
                                .await
                                {
                                    proxy_failover_count += 1;
                                    let next_label = next_proxy
                                        .pool_name
                                        .clone()
                                        .unwrap_or_else(|| next_proxy.source.to_string());
                                    upstream.proxy = Some(next_proxy);
                                    proxy_label = upstream
                                        .proxy
                                        .as_ref()
                                        .map(|p| p.pool_name.clone().unwrap_or_else(|| p.source.to_string()));
                                    proxy_redacted =
                                        upstream.proxy.as_ref().map(|p| super::proxy::redact_proxy_url(&p.url));
                                    proxy_pool_id = upstream.proxy.as_ref().and_then(|p| p.pool_id.clone());
                                    vpn_rotated_this_attempt = false;
                                    if upstream.opencode_session.is_some() {
                                        let fresh_ses = opencode::generate_session_id();
                                        let secret = upstream
                                            .connection
                                            .as_ref()
                                            .and_then(connection_secret)
                                            .unwrap_or_default();
                                        opencode::apply_headers(
                                            &mut upstream.headers,
                                            &upstream.provider_id,
                                            &target.upstream_model,
                                            &secret,
                                            &upstream.url,
                                            &fresh_ses,
                                            &downstream,
                                        );
                                        upstream.opencode_session = Some(fresh_ses);
                                    }
                                    if let Ok(fresh) =
                                        super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None)
                                    {
                                        client_http = fresh;
                                    }
                                    crate::services::console_log::push(format!(
                                        "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT ({code}) → switching proxy pool -> {next_label}",
                                        target.model_id
                                    ));
                                    continue 'vpn_retry;
                                }
                            } else if upstream.use_bun_transport {
                                crate::services::console_log::push(format!(
                                    "[WARN] [FALLBACK] {prov_upper} | {} | ⇄ ACC:{conn_label} LIMIT ({code}) → keeping proxy (no alternative pool / no direct fallback)",
                                    target.model_id
                                ));
                            }
                        }
                    }

                    let decision = if upstream.use_bun_transport && opencode::is_session_rejection(code, &text) {
                        // OpenCode free tier is noAuth and IP/session-scoped; locking the shared
                        // connection row for 256s blocks requests even after proxy/session rotation.
                        crate::services::console_log::push(format!(
                            "[WARN] [AUTH] {prov_upper} | {} | skipped account lock on free-tier {code} (session/IP scoped)",
                            target.model_id
                        ));
                        account_rotation::check_fallback_error(code, &text, 0, &upstream.provider_id)
                    } else if account_rotation::is_codebuddy_provider(&upstream.provider_id)
                        && let Some(parsed) = account_rotation::parse_codebuddy_error(&text)
                    {
                        if let Some(conn) = upstream.connection.as_ref() {
                            account_rotation::mark_account_unavailable(
                                conn,
                                parsed.status,
                                &parsed.message,
                                &upstream.provider_id,
                                Some(&target.model_id),
                                parsed.resets_at_ms,
                            )
                            .await
                        } else {
                            account_rotation::check_fallback_error(
                                parsed.status,
                                &parsed.message,
                                0,
                                &upstream.provider_id,
                            )
                        }
                    } else if let Some(conn) = upstream.connection.as_ref() {
                        account_rotation::mark_account_unavailable(
                            conn,
                            code,
                            &text,
                            &upstream.provider_id,
                            Some(&target.model_id),
                            None,
                        )
                        .await
                    } else {
                        account_rotation::check_fallback_error(code, &text, 0, &upstream.provider_id)
                    };

                    let formatted_err = format!("Upstream returned {status}: {text}");
                    if is_context_overflow_error(&text) {
                        if first_window_rejection.is_none() {
                            first_window_rejection = Some(FailedAttempt {
                                status: if code == 413 { 413 } else { 400 },
                                message: extract_error_message(&text).unwrap_or_else(|| text.clone()),
                                code: Some("context_length_exceeded"),
                                retry_after: None,
                            });
                        }
                        break_target_accounts = true;
                    } else if decision.should_fallback || code == 429 || code >= 500 || matches!(code, 401..=404) {
                        last_capacity_failure = Some(FailedAttempt {
                            status: code,
                            message: formatted_err.clone(),
                            code: None,
                            retry_after: None,
                        });
                    } else {
                        if first_request_defect.is_none() {
                            first_request_defect = Some(FailedAttempt {
                                status: code,
                                message: extract_error_message(&text).unwrap_or_else(|| text.clone()),
                                code: None,
                                retry_after: None,
                            });
                        }
                        break_target_accounts = true;
                    }
                    last_error = Some(formatted_err);
                    selected_response = None;
                    break;
                }

                selected_response = Some(response);
                break;
            }

            let Some(response) = selected_response else {
                if break_target_accounts {
                    break;
                }
                continue;
            };
            let content_type = response.content_type();

            let model_name = format!("{}/{}", target.provider_alias, target.model_id);
            let api_key_id = key_record
                .as_ref()
                .and_then(|k| k.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let est_prompt_tokens = (serde_json::to_string(&body).map(|s| s.len()).unwrap_or(0) / 4) as i64;

            if stream {
                let transparent_passthrough = opencode::is_opencode_family(&upstream.provider_id)
                    && downstream.is_opencode_cli()
                    && matches!(
                        (client, upstream.format),
                        (ClientFormat::OpenAi, UpstreamFormat::OpenAi)
                            | (ClientFormat::Responses, UpstreamFormat::OpenAiResponses)
                            | (ClientFormat::Claude, UpstreamFormat::Claude)
                    );
                let transform = StreamContext {
                    upstream: upstream.format,
                    client,
                    model: model_name.clone(),
                    requested_model: model_str.clone(),
                    is_combo: target.is_combo,
                    provider: target.provider_alias.clone(),
                    connection_id: upstream.connection_id.clone(),
                    api_key_id: api_key_id.clone(),
                    endpoint: endpoint.clone(),
                    started,
                    renamed_tools: renamed_tools.clone(),
                    client_tools: Arc::clone(&client_tools),
                    reasoning_alias_fields: upstream.reasoning_alias_fields,
                    transparent_passthrough,
                };
                let mut upstream_stream: Pin<Box<dyn Stream<Item = Result<Bytes, String>> + Send>>;
                let mut state = SseState::new();
                let mut usage_prompt = 0i64;
                let mut usage_completion = 0i64;
                let mut buffer: Vec<u8> = Vec::new();
                let mut resp_state = translator::ResponsesStreamState::default();
                let mut kiro_state = if transform.upstream == UpstreamFormat::Kiro {
                    Some(kiro::KiroStreamState::new(&transform.model, est_prompt_tokens))
                } else {
                    None
                };
                let mut prebuffered_frames: Vec<String> = Vec::new();
                let mut saw_usable_content = false;
                let mut saw_reasoning = false;
                let mut saw_no_retry_finish = false;
                let mut eof_reached = false;
                let mut is_complete_json = false;
                let mut peek_error: Option<(u16, String)> = None;

                let inspect_json_line = |line: &str,
                                         saw_usable_content: &mut bool,
                                         saw_reasoning: &mut bool,
                                         saw_no_retry_finish: &mut bool|
                 -> Option<(u16, String)> {
                    let trimmed = line.trim();
                    let json_str = if let Some(rest) = trimmed.strip_prefix("data:") {
                        let data = rest.trim();
                        if data == "[DONE]" || data.is_empty() {
                            return None;
                        }
                        data
                    } else if trimmed.starts_with('{') {
                        trimmed
                    } else {
                        return None;
                    };
                    let Ok(payload) = serde_json::from_str::<Value>(json_str) else {
                        return None;
                    };
                    if let Some(err) = detect_stream_error_payload(&payload) {
                        return Some(err);
                    }
                    let (u, r, nr) = line_has_usable_content(transform.upstream, &payload);
                    if u {
                        *saw_usable_content = true;
                    }
                    if r {
                        *saw_reasoning = true;
                    }
                    if nr {
                        *saw_no_retry_finish = true;
                    }
                    None
                };

                if content_type.contains("application/json") && transform.upstream != UpstreamFormat::Ollama {
                    match tokio::time::timeout(watch_cfg.first_chunk_timeout, response.bytes()).await {
                        Ok(raw) => {
                            if let Ok(payload) = serde_json::from_slice::<Value>(&raw) {
                                if let Some(err) = detect_stream_error_payload(&payload) {
                                    peek_error = Some(err);
                                } else {
                                    is_complete_json = true;
                                }
                            }
                            upstream_stream = Box::pin(futures::stream::once(async move { Ok(Bytes::from(raw)) }));
                        }
                        Err(_) => {
                            peek_error = Some((
                                504,
                                format!(
                                    "Upstream stream timed out waiting for JSON body after {}ms for {}/{}",
                                    watch_cfg.first_chunk_timeout.as_millis(),
                                    target.provider_alias,
                                    target.model_id
                                ),
                            ));
                            upstream_stream = Box::pin(futures::stream::empty());
                        }
                    }
                } else {
                    upstream_stream = response.bytes_stream();
                    // Instant first-chunk check: adds 0ms to TTFT while still catching
                    // 0-byte EOF, immediate transport errors, and first-chunk error/empty frames.
                    // Guarded by `first_chunk_timeout` so a hung upstream triggers pre-commit failover.
                    match tokio::time::timeout(watch_cfg.first_chunk_timeout, upstream_stream.next()).await {
                        Err(_) => {
                            peek_error = Some((
                                504,
                                format!(
                                    "Upstream stream timed out waiting for first chunk after {}ms for {}/{}",
                                    watch_cfg.first_chunk_timeout.as_millis(),
                                    target.provider_alias,
                                    target.model_id
                                ),
                            ));
                        }
                        Ok(Some(Ok(chunk))) => {
                            if let Some(ref mut ks) = kiro_state {
                                if let Ok(chunks) = ks.process_bytes(&chunk) {
                                    for openai_chunk in chunks {
                                        if let Some(err) = detect_stream_error_payload(&openai_chunk) {
                                            peek_error = Some(err);
                                            break;
                                        }
                                        let (u, r, nr) = line_has_usable_content(UpstreamFormat::OpenAi, &openai_chunk);
                                        if u {
                                            saw_usable_content = true;
                                        }
                                        if r {
                                            saw_reasoning = true;
                                        }
                                        if nr {
                                            saw_no_retry_finish = true;
                                        }
                                        let out = transform_openai_payload(
                                            &transform,
                                            &openai_chunk,
                                            &mut state,
                                            &mut usage_prompt,
                                            &mut usage_completion,
                                        );
                                        prebuffered_frames.extend(out);
                                    }
                                }
                                if peek_error.is_none()
                                    && (state.finished || state.saw_finish_reason || state.upstream_done)
                                    && !saw_usable_content
                                    && !saw_reasoning
                                    && !saw_no_retry_finish
                                {
                                    peek_error = Some((
                                        502,
                                        format!(
                                            "Upstream returned empty stream (no content before finish) for {}/{}",
                                            target.provider_alias, target.model_id
                                        ),
                                    ));
                                }
                            } else {
                                buffer.extend_from_slice(&chunk);
                                while let Some(index) = buffer.iter().position(|&b| b == b'\n') {
                                    let raw_line: Vec<u8> = buffer.drain(..=index).collect();
                                    let trimmed_bytes = raw_line
                                        .strip_suffix(b"\n")
                                        .unwrap_or(&raw_line)
                                        .strip_suffix(b"\r")
                                        .unwrap_or(raw_line.strip_suffix(b"\n").unwrap_or(&raw_line));
                                    let line = String::from_utf8_lossy(trimmed_bytes).into_owned();
                                    if let Some(err) = inspect_json_line(
                                        &line,
                                        &mut saw_usable_content,
                                        &mut saw_reasoning,
                                        &mut saw_no_retry_finish,
                                    ) {
                                        peek_error = Some(err);
                                        break;
                                    }
                                    let out = transform_line_with_state(
                                        &transform,
                                        &line,
                                        &mut state,
                                        &mut resp_state,
                                        &mut usage_prompt,
                                        &mut usage_completion,
                                    );
                                    prebuffered_frames.extend(out);
                                }
                                if peek_error.is_none() {
                                    let remainder = String::from_utf8_lossy(&buffer);
                                    let trimmed_rem = remainder.trim_start();
                                    if (trimmed_rem.starts_with('{') || trimmed_rem.starts_with("data:"))
                                        && let Some(err) = inspect_json_line(
                                            &remainder,
                                            &mut saw_usable_content,
                                            &mut saw_reasoning,
                                            &mut saw_no_retry_finish,
                                        )
                                    {
                                        peek_error = Some(err);
                                    }
                                }
                                if peek_error.is_none()
                                    && (state.finished || state.saw_finish_reason || state.upstream_done)
                                    && !saw_usable_content
                                    && !saw_reasoning
                                    && !saw_no_retry_finish
                                {
                                    peek_error = Some((
                                        502,
                                        format!(
                                            "Upstream returned empty stream (no content before finish) for {}/{}",
                                            target.provider_alias, target.model_id
                                        ),
                                    ));
                                }
                            }
                        }
                        Ok(Some(Err(err))) => {
                            peek_error = Some((
                                502,
                                format!(
                                    "Upstream stream failed before first content chunk for {}/{}: {err}",
                                    target.provider_alias, target.model_id
                                ),
                            ));
                        }
                        Ok(None) => {
                            eof_reached = true;
                            peek_error = Some((
                                502,
                                format!(
                                    "Upstream returned empty stream (0-byte EOF) for {}/{}",
                                    target.provider_alias, target.model_id
                                ),
                            ));
                        }
                    }
                }

                if let Some((err_status, err_msg)) = peek_error {
                    crate::services::console_log::push(format!(
                        "[WARN] [STREAM] {prov_upper} | {} | pre-commit failure ({err_status}): {err_msg}",
                        target.model_id
                    ));
                    if err_status == 504 {
                        let _ = crate::services::storage::observability::insert_error_log(&json!({
                            "provider": target.provider_alias,
                            "model": format!("{}/{}", target.provider_alias, target.model_id),
                            "endpoint": endpoint,
                            "statusCode": err_status,
                            "errorMessage": &err_msg,
                            "errorType": "stream_timeout",
                            "payload": {
                                "proxyPoolId": proxy_pool_id,
                                "proxyPoolName": proxy_label,
                                "proxyUrl": proxy_redacted,
                                "vpnRotated": vpn_rotated_any,
                            },
                        }))
                        .await;
                    }
                    if is_context_overflow_error(&err_msg) {
                        if first_window_rejection.is_none() {
                            first_window_rejection = Some(FailedAttempt {
                                status: if err_status == 413 { 413 } else { 400 },
                                message: err_msg.clone(),
                                code: Some("context_length_exceeded"),
                                retry_after: None,
                            });
                        }
                        last_error = Some(err_msg);
                        break;
                    }
                    let (mut err_status, mut err_msg) = (err_status, err_msg);
                    let mut cb_resets_at_ms = None;
                    if account_rotation::is_codebuddy_provider(&upstream.provider_id)
                        && let Some(parsed) = account_rotation::parse_codebuddy_error(&err_msg)
                    {
                        err_status = parsed.status;
                        err_msg = parsed.message;
                        cb_resets_at_ms = parsed.resets_at_ms;
                    }
                    let decision = if let Some(conn) = upstream.connection.as_ref() {
                        account_rotation::mark_account_unavailable(
                            conn,
                            err_status,
                            &err_msg,
                            &upstream.provider_id,
                            Some(&target.model_id),
                            cb_resets_at_ms,
                        )
                        .await
                    } else {
                        account_rotation::check_fallback_error(err_status, &err_msg, 0, &upstream.provider_id)
                    };
                    if decision.should_fallback
                        || err_status == 429
                        || err_status >= 500
                        || matches!(err_status, 401..=404)
                    {
                        last_capacity_failure = Some(FailedAttempt {
                            status: err_status,
                            message: err_msg.clone(),
                            code: None,
                            retry_after: None,
                        });
                        last_error = Some(err_msg);
                        continue;
                    }
                    if first_request_defect.is_none() {
                        first_request_defect = Some(FailedAttempt {
                            status: err_status,
                            message: err_msg.clone(),
                            code: None,
                            retry_after: None,
                        });
                    }
                    last_error = Some(err_msg);
                    break;
                }

                if let Some(conn) = upstream.connection.as_ref() {
                    account_rotation::record_account_success(conn, &upstream.provider_id, Some(&target.model_id)).await;
                }

                let streamed = Streamed::channel(move |sender| async move {
                    use futures::StreamExt;
                    macro_rules! send_guarded {
                        ($frame:expr) => {{
                            let fut = sender.send($frame);
                            match watch_cfg.client_write_timeout {
                                Some(dur) => matches!(tokio::time::timeout(dur, fut).await, Ok(Ok(()))),
                                None => fut.await.is_ok(),
                            }
                        }};
                    }
                    let mut client_disconnected = false;
                    let mut stream_failure: Option<StreamFailure> = None;
                    let mut saw_meaningful_progress =
                        saw_usable_content || saw_reasoning || saw_no_retry_finish || !prebuffered_frames.is_empty();
                    let mut last_progress_at = tokio::time::Instant::now();
                    let mut last_client_write_at = tokio::time::Instant::now();
                    let mut finished_at: Option<tokio::time::Instant> =
                        (state.saw_finish_reason || state.finished).then(tokio::time::Instant::now);

                    for frame in prebuffered_frames {
                        if !send_guarded!(frame) {
                            client_disconnected = true;
                            break;
                        }
                        last_client_write_at = tokio::time::Instant::now();
                    }
                    if !client_disconnected && !eof_reached && !state.upstream_done {
                        if let Some(mut ks) = kiro_state {
                            'kiro: loop {
                                let deadline = if let Some(fin_at) = finished_at {
                                    fin_at + watch_cfg.post_finish_grace
                                } else if saw_meaningful_progress {
                                    last_progress_at + watch_cfg.stall_timeout
                                } else {
                                    last_progress_at + watch_cfg.first_chunk_timeout
                                };
                                let hb_deadline = watch_cfg.heartbeat_interval.map(|hb| last_client_write_at + hb);
                                tokio::select! {
                                    biased;
                                    () = sender.closed() => {
                                        client_disconnected = true;
                                        break 'kiro;
                                    }
                                    item = upstream_stream.next() => {
                                        match item {
                                            None => break 'kiro,
                                            Some(Err(err)) => {
                                                stream_failure = Some(StreamFailure::UpstreamError(err));
                                                break 'kiro;
                                            }
                                            Some(Ok(chunk)) => {
                                                match ks.process_bytes(&chunk) {
                                                    Ok(chunks) => {
                                                        if !chunks.is_empty() || !chunk.is_empty() {
                                                            saw_meaningful_progress = true;
                                                            last_progress_at = tokio::time::Instant::now();
                                                        }
                                                        for openai_chunk in chunks {
                                                            if let Some((status, message)) = detect_stream_error_payload(&openai_chunk) {
                                                                stream_failure = Some(StreamFailure::ProtocolError { status, message });
                                                                break 'kiro;
                                                            }
                                                            let out = transform_openai_payload(
                                                                &transform,
                                                                &openai_chunk,
                                                                &mut state,
                                                                &mut usage_prompt,
                                                                &mut usage_completion,
                                                            );
                                                            for frame in out {
                                                                if !send_guarded!(frame) {
                                                                    client_disconnected = true;
                                                                    break 'kiro;
                                                                }
                                                                last_client_write_at = tokio::time::Instant::now();
                                                            }
                                                            if state.upstream_done {
                                                                break 'kiro;
                                                            }
                                                        }
                                                        if finished_at.is_none() && (state.saw_finish_reason || state.finished) {
                                                            finished_at = Some(tokio::time::Instant::now());
                                                        }
                                                    }
                                                    Err(err) => {
                                                        stream_failure = Some(StreamFailure::UpstreamError(err));
                                                        break 'kiro;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    _ = tokio::time::sleep_until(deadline) => {
                                        if finished_at.is_some() {
                                            break 'kiro;
                                        }
                                        stream_failure = Some(StreamFailure::Stalled {
                                            idle_ms: last_progress_at.elapsed().as_millis() as u64,
                                            phase: if saw_meaningful_progress { "mid-stream" } else { "waiting for first content" },
                                        });
                                        break 'kiro;
                                    }
                                    _ = async {
                                        match hb_deadline {
                                            Some(at) => tokio::time::sleep_until(at).await,
                                            None => std::future::pending::<()>().await,
                                        }
                                    } => {
                                        if !send_guarded!(": keepalive\n\n".to_string()) {
                                            client_disconnected = true;
                                            break 'kiro;
                                        }
                                        last_client_write_at = tokio::time::Instant::now();
                                    }
                                }
                            }
                            drop(upstream_stream);
                            if !client_disconnected && stream_failure.is_none() && !state.upstream_done {
                                match ks.finish_chunks() {
                                    Ok(chunks) => {
                                        'kiro_fin: for openai_chunk in chunks {
                                            let out = transform_openai_payload(
                                                &transform,
                                                &openai_chunk,
                                                &mut state,
                                                &mut usage_prompt,
                                                &mut usage_completion,
                                            );
                                            for frame in out {
                                                if !send_guarded!(frame) {
                                                    client_disconnected = true;
                                                    break 'kiro_fin;
                                                }
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        stream_failure = Some(StreamFailure::UpstreamError(err));
                                    }
                                }
                            }
                            usage_prompt = ks.prompt_tokens;
                            usage_completion = ks.completion_tokens;
                        } else {
                            'sse: loop {
                                let deadline = if let Some(fin_at) = finished_at {
                                    fin_at + watch_cfg.post_finish_grace
                                } else if saw_meaningful_progress {
                                    last_progress_at + watch_cfg.stall_timeout
                                } else {
                                    last_progress_at + watch_cfg.first_chunk_timeout
                                };
                                let hb_deadline = watch_cfg.heartbeat_interval.map(|hb| last_client_write_at + hb);
                                tokio::select! {
                                    biased;
                                    () = sender.closed() => {
                                        client_disconnected = true;
                                        break 'sse;
                                    }
                                    item = upstream_stream.next() => {
                                        match item {
                                            None => break 'sse,
                                            Some(Err(err)) => {
                                                stream_failure = Some(StreamFailure::UpstreamError(err));
                                                break 'sse;
                                            }
                                            Some(Ok(chunk)) => {
                                                let prev_buf_len = buffer.len();
                                                let mut chunk_had_progress = false;
                                                buffer.extend_from_slice(&chunk);
                                                while let Some(index) = buffer.iter().position(|&b| b == b'\n') {
                                                    let raw_line: Vec<u8> = buffer.drain(..=index).collect();
                                                    let trimmed_bytes = raw_line
                                                        .strip_suffix(b"\n")
                                                        .unwrap_or(&raw_line)
                                                        .strip_suffix(b"\r")
                                                        .unwrap_or(raw_line.strip_suffix(b"\n").unwrap_or(&raw_line));
                                                    let line = String::from_utf8_lossy(trimmed_bytes).into_owned();
                                                    if !line_is_non_progress_keepalive(&line) {
                                                        chunk_had_progress = true;
                                                    }
                                                    if !transform.transparent_passthrough
                                                        && let Some(rest) = line.trim().strip_prefix("data:")
                                                    {
                                                        let data = rest.trim();
                                                        if data != "[DONE]"
                                                            && !data.is_empty()
                                                            && let Ok(payload) = serde_json::from_str::<Value>(data)
                                                            && let Some((status, message)) = detect_stream_error_payload(&payload)
                                                        {
                                                            stream_failure = Some(StreamFailure::ProtocolError { status, message });
                                                            break 'sse;
                                                        }
                                                    }
                                                    let out = transform_line_with_state(
                                                        &transform,
                                                        &line,
                                                        &mut state,
                                                        &mut resp_state,
                                                        &mut usage_prompt,
                                                        &mut usage_completion,
                                                    );
                                                    for frame in out {
                                                        if !send_guarded!(frame) {
                                                            client_disconnected = true;
                                                            break 'sse;
                                                        }
                                                        last_client_write_at = tokio::time::Instant::now();
                                                    }
                                                    if state.upstream_done {
                                                        break 'sse;
                                                    }
                                                }
                                                if chunk_had_progress
                                                    || (buffer.len() > prev_buf_len && buffer_has_non_comment_data(&buffer))
                                                {
                                                    saw_meaningful_progress = true;
                                                    last_progress_at = tokio::time::Instant::now();
                                                }
                                                if finished_at.is_none() && (state.saw_finish_reason || state.finished) {
                                                    finished_at = Some(tokio::time::Instant::now());
                                                }
                                            }
                                        }
                                    }
                                    _ = tokio::time::sleep_until(deadline) => {
                                        if finished_at.is_some() {
                                            break 'sse;
                                        }
                                        stream_failure = Some(StreamFailure::Stalled {
                                            idle_ms: last_progress_at.elapsed().as_millis() as u64,
                                            phase: if saw_meaningful_progress { "mid-stream" } else { "waiting for first content" },
                                        });
                                        break 'sse;
                                    }
                                    _ = async {
                                        match hb_deadline {
                                            Some(at) => tokio::time::sleep_until(at).await,
                                            None => std::future::pending::<()>().await,
                                        }
                                    } => {
                                        if !send_guarded!(": keepalive\n\n".to_string()) {
                                            client_disconnected = true;
                                            break 'sse;
                                        }
                                        last_client_write_at = tokio::time::Instant::now();
                                    }
                                }
                            }
                            drop(upstream_stream);
                            if !client_disconnected
                                && stream_failure.is_none()
                                && !state.upstream_done
                                && !buffer.is_empty()
                            {
                                let trimmed_bytes = buffer.strip_suffix(b"\r").unwrap_or(&buffer);
                                let line = String::from_utf8_lossy(trimmed_bytes).into_owned();
                                if !transform.transparent_passthrough
                                    && let Some(rest) = line.trim().strip_prefix("data:")
                                {
                                    let data = rest.trim();
                                    if data != "[DONE]"
                                        && !data.is_empty()
                                        && let Ok(payload) = serde_json::from_str::<Value>(data)
                                        && let Some((status, message)) = detect_stream_error_payload(&payload)
                                    {
                                        stream_failure = Some(StreamFailure::ProtocolError { status, message });
                                    }
                                }
                                if stream_failure.is_none() {
                                    let out = transform_line_with_state(
                                        &transform,
                                        &line,
                                        &mut state,
                                        &mut resp_state,
                                        &mut usage_prompt,
                                        &mut usage_completion,
                                    );
                                    for frame in out {
                                        if !send_guarded!(frame) {
                                            client_disconnected = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        drop(upstream_stream);
                    }
                    if !client_disconnected
                        && stream_failure.is_none()
                        && !is_complete_json
                        && !state.saw_finish_reason
                        && !state.upstream_done
                        && !state.finished
                    {
                        stream_failure = Some(StreamFailure::Truncated);
                    }
                    if !client_disconnected {
                        if let Some(ref fail) = stream_failure {
                            let (err_status, err_code, _err_type, err_msg) = fail.describe(&transform.model);
                            let err_frame = stream_error_frame(
                                transform.client,
                                &state.id,
                                &transform.model,
                                err_status,
                                err_code,
                                &err_msg,
                            );
                            if !send_guarded!(err_frame) {
                                client_disconnected = true;
                            }
                        } else {
                            let tail = finish_stream(&transform, &mut state, usage_prompt, usage_completion);
                            for frame in tail {
                                if !send_guarded!(frame) {
                                    client_disconnected = true;
                                    break;
                                }
                            }
                        }
                    }
                    if usage_prompt == 0 && est_prompt_tokens > 0 {
                        usage_prompt = est_prompt_tokens;
                    }
                    if usage_completion == 0 && state.est_completion_bytes > 0 {
                        usage_completion = ((state.est_completion_bytes as i64) / 4).max(1);
                    }
                    let req_status = if client_disconnected {
                        "aborted"
                    } else if matches!(stream_failure, Some(StreamFailure::Stalled { .. })) {
                        "stalled"
                    } else if matches!(stream_failure, Some(StreamFailure::Truncated)) {
                        "truncated"
                    } else if stream_failure.is_some() {
                        "error"
                    } else {
                        "success"
                    };
                    let latency_ms = transform.started.elapsed().as_millis() as i64;
                    if req_status == "success"
                        && let Some(ref pid) = proxy_pool_id
                    {
                        super::proxy::record_proxy_latency(pid, latency_ms);
                        super::proxy::mark_proxy_healthy(&transform.provider, pid);
                    }
                    let cost = estimate_request_cost(
                        &transform.provider,
                        transform.model.split('/').nth(1).unwrap_or(&transform.model),
                        usage_prompt,
                        usage_completion,
                    )
                    .await;
                    let proxy_suffix = proxy_label
                        .as_deref()
                        .map(|n| format!(" · proxy={n}"))
                        .unwrap_or_default();
                    let vpn_suffix = if vpn_rotated_any { " · vpn-rotated" } else { "" };
                    if let Some(ref fail) = stream_failure {
                        let (err_status, _err_code, err_type, err_msg) = fail.describe(&transform.model);
                        crate::services::console_log::push(format!(
                            "[WARN] [STREAM] {prov_upper} | {} | ✗ {req_status} {latency_ms}ms · {} · IN {usage_prompt} · OUT {usage_completion}{proxy_suffix}{vpn_suffix} ({err_msg})",
                            transform.model.split('/').nth(1).unwrap_or(&transform.model),
                            transform.model
                        ));
                        let _ = crate::services::storage::observability::insert_error_log(&json!({
                            "provider": transform.provider,
                            "model": transform.model,
                            "endpoint": transform.endpoint,
                            "statusCode": err_status,
                            "errorMessage": err_msg,
                            "errorType": err_type,
                            "payload": {
                                "proxyPoolId": proxy_pool_id,
                                "proxyPoolName": proxy_label,
                                "proxyUrl": proxy_redacted,
                                "vpnRotated": vpn_rotated_any,
                            },
                        }))
                        .await;
                    } else {
                        crate::services::console_log::push(format!(
                            "[INFO] [CHAT] {prov_upper} | {} | ✓ {} {latency_ms}ms · {} · IN {usage_prompt} · OUT {usage_completion}{proxy_suffix}{vpn_suffix}",
                            transform.model.split('/').nth(1).unwrap_or(&transform.model),
                            if client_disconnected { "ABORTED" } else { "DONE" },
                            transform.model
                        ));
                    }
                    let _ = crate::services::storage::observability::insert_request_detail(&json!({
                        "id": state.request_id,
                        "provider": transform.provider,
                        "model": transform.model,
                        "connectionId": transform.connection_id,
                        "status": req_status,
                        "endpoint": transform.endpoint,
                        "client": match transform.client { ClientFormat::OpenAi => "openai", ClientFormat::Claude => "claude", ClientFormat::Responses => "responses", ClientFormat::Gemini => "gemini" },
                        "promptTokens": usage_prompt,
                        "completionTokens": usage_completion,
                        "latencyMs": latency_ms,
                        "proxyPoolId": proxy_pool_id,
                        "proxyPoolName": proxy_label,
                        "proxyUrl": proxy_redacted,
                        "vpnRotated": vpn_rotated_any,
                    }))
                    .await;
                    let _ = usage::record(&usage::UsageEntry {
                        provider: &transform.provider,
                        model: &transform.model,
                        requested_model: Some(&transform.requested_model),
                        is_combo: transform.is_combo,
                        connection_id: transform.connection_id.as_deref(),
                        api_key: transform.api_key_id.as_deref(),
                        endpoint: &transform.endpoint,
                        prompt_tokens: usage_prompt,
                        completion_tokens: usage_completion,
                        cached_tokens: state.cached_tokens,
                        cost,
                        status: req_status,
                        request_id: &state.request_id,
                        latency_ms: Some(latency_ms),
                        ttft_ms: state.ttft_ms,
                        cached: state.cached_tokens > 0,
                        meta: None,
                    })
                    .await;
                    if let Some(key_id) = &transform.api_key_id {
                        let _ = api_keys::add_usage(key_id, usage_prompt + usage_completion, 1).await;
                        if cost > 0.0 {
                            let _ = api_keys::add_cost(key_id, cost).await;
                        }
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

            let raw_bytes = match tokio::time::timeout(watch_cfg.non_stream_body_timeout, response.bytes()).await {
                Ok(b) => b,
                Err(_) => {
                    let msg = format!(
                        "Upstream response body timed out after {}ms for {}/{}",
                        watch_cfg.non_stream_body_timeout.as_millis(),
                        target.provider_alias,
                        target.model_id
                    );
                    crate::services::console_log::push(format!("[WARN] [STREAM] {msg}"));
                    last_capacity_failure = Some(FailedAttempt {
                        status: 504,
                        message: msg.clone(),
                        code: None,
                        retry_after: None,
                    });
                    last_error = Some(msg);
                    continue;
                }
            };
            let looks_sse = content_type.contains("text/event-stream")
                || raw_bytes.starts_with(b"data:")
                || raw_bytes.starts_with(b"event:");

            let mut openai_equivalent = match upstream.format {
                UpstreamFormat::Kiro => {
                    match kiro::decode_response_to_openai(&raw_bytes, &model_name, est_prompt_tokens) {
                        Ok(val) => val,
                        Err(err) => {
                            let msg = format!(
                                "Kiro decode error for {}/{}: {err}",
                                target.provider_alias, target.model_id
                            );
                            crate::services::console_log::push(format!("[WARN] {msg}"));
                            last_capacity_failure = Some(FailedAttempt {
                                status: 502,
                                message: msg.clone(),
                                code: None,
                                retry_after: None,
                            });
                            last_error = Some(msg);
                            continue;
                        }
                    }
                }
                UpstreamFormat::OpenAiResponses => {
                    if looks_sse {
                        match translator::collect_openai_sse_to_response(&raw_bytes, &model_name, true) {
                            Ok(val) => val,
                            Err(err) => {
                                let msg = format!(
                                    "Responses SSE error for {}/{}: {err}",
                                    target.provider_alias, target.model_id
                                );
                                crate::services::console_log::push(format!("[WARN] {msg}"));
                                last_capacity_failure = Some(FailedAttempt {
                                    status: 502,
                                    message: msg.clone(),
                                    code: None,
                                    retry_after: None,
                                });
                                last_error = Some(msg);
                                continue;
                            }
                        }
                    } else {
                        let Ok(json_val) = serde_json::from_slice::<Value>(&raw_bytes) else {
                            let msg = format!(
                                "Upstream returned non-JSON body for {}/{}",
                                target.provider_alias, target.model_id
                            );
                            last_capacity_failure = Some(FailedAttempt {
                                status: 502,
                                message: msg.clone(),
                                code: None,
                                retry_after: None,
                            });
                            last_error = Some(msg);
                            continue;
                        };
                        translator::responses_json_to_openai_response(&json_val, &model_name)
                    }
                }
                UpstreamFormat::OpenAi if upstream_stream || looks_sse => {
                    if looks_sse {
                        match translator::collect_openai_sse_to_response(&raw_bytes, &model_name, false) {
                            Ok(val) => val,
                            Err(err) => {
                                let msg = format!(
                                    "Upstream SSE error for {}/{}: {err}",
                                    target.provider_alias, target.model_id
                                );
                                last_capacity_failure = Some(FailedAttempt {
                                    status: 502,
                                    message: msg.clone(),
                                    code: None,
                                    retry_after: None,
                                });
                                last_error = Some(msg);
                                continue;
                            }
                        }
                    } else {
                        let Ok(json_val) = serde_json::from_slice::<Value>(&raw_bytes) else {
                            let msg = format!(
                                "Upstream returned non-JSON body for {}/{}",
                                target.provider_alias, target.model_id
                            );
                            last_capacity_failure = Some(FailedAttempt {
                                status: 502,
                                message: msg.clone(),
                                code: None,
                                retry_after: None,
                            });
                            last_error = Some(msg);
                            continue;
                        };
                        if json_val.get("error").is_some() {
                            let err_text =
                                detect_stream_error_payload(&json_val)
                                    .map(|(_, m)| m)
                                    .unwrap_or_else(|| {
                                        format!(
                                            "Upstream returned error payload for {}/{}",
                                            target.provider_alias, target.model_id
                                        )
                                    });
                            if is_context_overflow_error(&err_text) {
                                if first_window_rejection.is_none() {
                                    first_window_rejection = Some(FailedAttempt {
                                        status: 400,
                                        message: err_text.clone(),
                                        code: Some("context_length_exceeded"),
                                        retry_after: None,
                                    });
                                }
                                last_error = Some(err_text);
                                break;
                            }
                            last_capacity_failure = Some(FailedAttempt {
                                status: 502,
                                message: err_text.clone(),
                                code: None,
                                retry_after: None,
                            });
                            last_error = Some(err_text);
                            continue;
                        }
                        json_val
                    }
                }
                UpstreamFormat::Antigravity => {
                    let Ok(json_val) = serde_json::from_slice::<Value>(&raw_bytes) else {
                        let msg = format!(
                            "Upstream returned non-JSON body for {}/{}",
                            target.provider_alias, target.model_id
                        );
                        last_capacity_failure = Some(FailedAttempt {
                            status: 502,
                            message: msg.clone(),
                            code: None,
                            retry_after: None,
                        });
                        last_error = Some(msg);
                        continue;
                    };
                    if json_val.get("error").is_some() {
                        let err_text = detect_stream_error_payload(&json_val)
                            .map(|(_, m)| m)
                            .unwrap_or_else(|| {
                                format!(
                                    "Upstream returned error payload for {}/{}",
                                    target.provider_alias, target.model_id
                                )
                            });
                        if is_context_overflow_error(&err_text) {
                            if first_window_rejection.is_none() {
                                first_window_rejection = Some(FailedAttempt {
                                    status: 400,
                                    message: err_text.clone(),
                                    code: Some("context_length_exceeded"),
                                    retry_after: None,
                                });
                            }
                            last_error = Some(err_text);
                            break;
                        }
                        last_capacity_failure = Some(FailedAttempt {
                            status: 502,
                            message: err_text.clone(),
                            code: None,
                            retry_after: None,
                        });
                        last_error = Some(err_text);
                        continue;
                    }
                    let inner = json_val.get("response").unwrap_or(&json_val);
                    translator::gemini_to_openai_response(inner, &model_name)
                }
                _ => {
                    let Ok(upstream_json) = serde_json::from_slice::<Value>(&raw_bytes) else {
                        let msg = format!(
                            "Upstream returned non-JSON body for {}/{}",
                            target.provider_alias, target.model_id
                        );
                        crate::services::console_log::push(format!("[WARN] {msg}"));
                        last_capacity_failure = Some(FailedAttempt {
                            status: 502,
                            message: msg.clone(),
                            code: None,
                            retry_after: None,
                        });
                        last_error = Some(msg);
                        continue;
                    };
                    if upstream_json.get("error").is_some() {
                        let err_text = detect_stream_error_payload(&upstream_json)
                            .map(|(_, m)| m)
                            .unwrap_or_else(|| {
                                format!(
                                    "Upstream returned error payload for {}/{}",
                                    target.provider_alias, target.model_id
                                )
                            });
                        crate::services::console_log::push(format!("[WARN] {err_text}"));
                        if is_context_overflow_error(&err_text) {
                            if first_window_rejection.is_none() {
                                first_window_rejection = Some(FailedAttempt {
                                    status: 400,
                                    message: err_text.clone(),
                                    code: Some("context_length_exceeded"),
                                    retry_after: None,
                                });
                            }
                            last_error = Some(err_text);
                            break;
                        }
                        last_capacity_failure = Some(FailedAttempt {
                            status: 502,
                            message: err_text.clone(),
                            code: None,
                            retry_after: None,
                        });
                        last_error = Some(err_text);
                        continue;
                    }
                    match upstream.format {
                        UpstreamFormat::OpenAi => upstream_json,
                        UpstreamFormat::Claude => translator::claude_to_openai_response(&upstream_json, &model_name),
                        UpstreamFormat::Gemini | UpstreamFormat::Vertex => {
                            translator::gemini_to_openai_response(&upstream_json, &model_name)
                        }
                        UpstreamFormat::Ollama => ollama_to_openai_response(&upstream_json, &model_name),
                        _ => upstream_json,
                    }
                }
            };

            opencode::restore_tool_names(&mut openai_equivalent, &renamed_tools);
            if !has_valid_openai_choices(&openai_equivalent) {
                let msg = format!(
                    "Upstream returned no choices for {}/{}",
                    target.provider_alias, target.model_id
                );
                crate::services::console_log::push(format!("[WARN] {msg}"));
                last_capacity_failure = Some(FailedAttempt {
                    status: 502,
                    message: msg.clone(),
                    code: None,
                    retry_after: None,
                });
                last_error = Some(msg);
                continue;
            }
            let (prompt_tokens, completion_tokens) = usage_from_openai(&openai_equivalent);
            let cached_tokens = cached_tokens_from_openai(&openai_equivalent);
            let request_id = uuid::Uuid::new_v4().to_string();
            let latency_ms = started.elapsed().as_millis() as i64;
            if let Some(ref pid) = proxy_pool_id {
                super::proxy::record_proxy_latency(pid, latency_ms);
                super::proxy::mark_proxy_healthy(&upstream.provider_id, pid);
            }
            let proxy_suffix = proxy_label
                .as_deref()
                .map(|n| format!(" · proxy={n}"))
                .unwrap_or_default();
            let vpn_suffix = if vpn_rotated_any { " · vpn-rotated" } else { "" };
            crate::services::console_log::push(format!(
                "[INFO] [CHAT] {prov_upper} | {} | ✓ DONE {latency_ms}ms · {model_name} · IN {prompt_tokens} · OUT {completion_tokens}{proxy_suffix}{vpn_suffix}",
                target.model_id
            ));
            let req_cost = estimate_request_cost(
                &target.provider_alias,
                &target.model_id,
                prompt_tokens,
                completion_tokens,
            )
            .await;
            let _ = usage::record(&usage::UsageEntry {
                provider: &target.provider_alias,
                model: &model_name,
                requested_model: Some(&model_str),
                is_combo: target.is_combo,
                connection_id: upstream.connection_id.as_deref(),
                api_key: api_key_id.as_deref(),
                endpoint: &endpoint,
                prompt_tokens,
                completion_tokens,
                cached_tokens,
                cost: req_cost,
                status: "success",
                request_id: &request_id,
                latency_ms: Some(latency_ms),
                ttft_ms: None,
                cached: cached_tokens > 0,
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
                "proxyPoolId": proxy_pool_id,
                "proxyPoolName": proxy_label,
                "proxyUrl": proxy_redacted,
                "vpnRotated": vpn_rotated_any,
                "request": body,
                "response": openai_equivalent,
            }))
            .await;
            if let Some(key_id) = &api_key_id {
                let _ = api_keys::add_usage(key_id, prompt_tokens + completion_tokens, 1).await;
                if req_cost > 0.0 {
                    let _ = api_keys::add_cost(key_id, req_cost).await;
                }
            }

            if let Some(conn) = upstream.connection.as_ref() {
                account_rotation::record_account_success(conn, &upstream.provider_id, Some(&target.model_id)).await;
            }
            let mut client_json = openai_to_client_response(client, openai_equivalent, &model_name);
            if client == ClientFormat::Claude {
                claude_compat::reconcile_claude_response(&mut client_json, &client_tools);
            }
            return Ok(Response::new(Json(client_json)));
        }
    }

    if let Some(defect) = first_request_defect {
        return Ok(error_response_with_code(
            client,
            defect.status,
            &defect.message,
            defect.code,
        ));
    }
    if let Some(cap) = last_capacity_failure {
        let status = if cap.status == 429 || cap.status >= 500 {
            cap.status
        } else if is_combo || first_window_rejection.is_some() {
            503
        } else if cap.status == 0 {
            502
        } else {
            cap.status
        };
        let mut msg = cap.message;
        if first_window_rejection.is_some() {
            msg.push_str(" (other combo members rejected the prompt for exceeding their context window)");
        }
        if let Some(ref retry) = earliest_retry_after
            && !msg.contains("reset after")
        {
            let hint = account_rotation::format_retry_after(retry);
            if !hint.is_empty() {
                msg.push_str(&format!(" ({hint})"));
            }
        }
        return Ok(error_response_with_code(client, status, &msg, cap.code));
    }
    if let Some(wr) = first_window_rejection {
        return Ok(error_response_with_code(
            client,
            wr.status,
            &wr.message,
            wr.code.or(Some("context_length_exceeded")),
        ));
    }
    Ok(error_response(
        client,
        502,
        &last_error.unwrap_or_else(|| "All upstream attempts failed".to_string()),
    ))
}

fn is_rate_limit_or_quota(status: u16, body: &str) -> bool {
    if status == 429 {
        return true;
    }
    let lower = body.to_ascii_lowercase();
    (status == 402 && lower.contains("monthly_request_count"))
        || lower.contains("freeusagelimiterror")
        || lower.contains("rate_limit_exceeded")
        || lower.contains("usage exceeds frequency limit")
}

fn format_vpn_rotate_detail(rot: &super::vpn_rotation::VpnRotateResult) -> String {
    if rot.from_cooldown {
        return " (cooldown)".to_string();
    }
    let mut parts = Vec::new();
    if let (Some(old_ip), Some(new_ip)) = (&rot.old_ip, &rot.new_ip) {
        parts.push(format!("{old_ip} -> {new_ip}"));
    } else if let Some(new_ip) = &rot.new_ip {
        parts.push(format!("ip={new_ip}"));
    }
    if let Some(profile) = &rot.profile {
        parts.push(format!("profile={profile}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

struct FailedAttempt {
    status: u16,
    message: String,
    code: Option<&'static str>,
    #[allow(dead_code)]
    retry_after: Option<String>,
}

const CONTEXT_OVERFLOW_PATTERNS: &[&str] = &[
    "only answers up to",
    "context_length_exceeded",
    "context length exceeded",
    "maximum context length",
    "prompt is too long",
    "input is too long",
    "too many tokens",
    "reduce the length of the messages",
    "exceeds the maximum number of tokens",
    "exceeds the context window",
    "exceeded the context window",
];

/// Returns true when the error wording indicates the prompt did not fit this member's context window.
/// Deliberately excludes output-length complaints such as `max_tokens exceeds the model's maximum output capacity`.
pub fn is_context_overflow_error(error_text: &str) -> bool {
    let lower = error_text.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    CONTEXT_OVERFLOW_PATTERNS.iter().any(|p| lower.contains(p))
}

fn extract_error_message(raw: &str) -> Option<String> {
    if let Ok(parsed) = serde_json::from_str::<Value>(raw)
        && let Some(msg) = parsed
            .pointer("/error/message")
            .or_else(|| parsed.get("message"))
            .or_else(|| parsed.get("error").filter(|v| v.is_string()))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(msg.to_string());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn detect_stream_error_payload(payload: &Value) -> Option<(u16, String)> {
    let err_opt = if let Some(e) = payload.get("error").filter(|v| !v.is_null()) {
        Some(e)
    } else if payload.get("type").and_then(Value::as_str) == Some("error") {
        payload.get("error").or(Some(payload))
    } else if payload.get("type").and_then(Value::as_str) == Some("response.failed") {
        payload
            .pointer("/response/error")
            .or_else(|| payload.get("error"))
            .or(Some(payload))
    } else {
        None
    };
    if let Some(err_val) = err_opt {
        let msg = err_val
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| err_val.as_str())
            .or_else(|| payload.get("message").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| err_val.to_string());

        let explicit_status = err_val
            .get("status")
            .or_else(|| err_val.get("status_code"))
            .or_else(|| err_val.get("code"))
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())))
            .filter(|&c| (400..=599).contains(&c))
            .map(|c| c as u16);

        let status = if let Some(st) = explicit_status {
            st
        } else if is_rate_limit_or_quota(0, &msg) || msg.to_ascii_lowercase().contains("overloaded") {
            429
        } else if is_context_overflow_error(&msg) {
            400
        } else {
            502
        };

        return Some((status, msg));
    }

    if payload.get("choices").is_none()
        && payload.get("candidates").is_none()
        && let Some(code) = payload.get("code").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        && code != 0
        && code != 200
    {
        if let Some(parsed) = account_rotation::parse_codebuddy_error(&payload.to_string()) {
            return Some((parsed.status, parsed.message));
        }
        let msg = payload
            .get("msg")
            .or_else(|| payload.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Upstream error code {code}"));
        let status = if matches!(code, 11101 | 11128 | 11133 | 400001) {
            400
        } else if (400..=599).contains(&code) {
            code as u16
        } else if is_rate_limit_or_quota(0, &msg) {
            429
        } else if is_context_overflow_error(&msg) {
            400
        } else {
            502
        };
        return Some((status, msg));
    }

    None
}

fn line_has_usable_content(upstream_fmt: UpstreamFormat, payload: &Value) -> (bool, bool, bool) {
    let mut usable = false;
    let mut reasoning_only = false;
    let mut no_retry_finish = false;

    match upstream_fmt {
        UpstreamFormat::OpenAi | UpstreamFormat::Ollama | UpstreamFormat::Kiro => {
            if let Some(choice) = payload
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
            {
                if let Some(finish) = choice.get("finish_reason").and_then(Value::as_str)
                    && matches!(finish.to_ascii_lowercase().as_str(), "content_filter" | "refusal")
                {
                    no_retry_finish = true;
                }
                for field in ["delta", "message"] {
                    if let Some(obj) = choice.get(field) {
                        if obj
                            .get("content")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                            || obj
                                .get("content")
                                .and_then(Value::as_array)
                                .is_some_and(|a| !a.is_empty())
                            || obj
                                .get("tool_calls")
                                .and_then(Value::as_array)
                                .is_some_and(|a| !a.is_empty())
                            || obj.get("function_call").is_some_and(Value::is_object)
                        {
                            usable = true;
                        }
                        if obj
                            .get("reasoning_content")
                            .or_else(|| obj.get("reasoning"))
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                        {
                            reasoning_only = true;
                        }
                    }
                }
            }
            if upstream_fmt == UpstreamFormat::Ollama
                && let Some(msg) = payload.get("message")
                && (msg
                    .get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                    || msg
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty()))
            {
                usable = true;
            }
        }
        UpstreamFormat::Claude => match payload.get("type").and_then(Value::as_str) {
            Some("content_block_delta") => {
                if let Some(delta) = payload.get("delta") {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if delta.get("text").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                                usable = true;
                            }
                        }
                        Some("input_json_delta") => {
                            if delta
                                .get("partial_json")
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.is_empty())
                            {
                                usable = true;
                            }
                        }
                        Some("thinking_delta")
                            if delta
                                .get("thinking")
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.is_empty()) =>
                        {
                            reasoning_only = true;
                        }
                        _ => {}
                    }
                }
            }
            Some("content_block_start") => {
                if let Some(cb) = payload.get("content_block") {
                    match cb.get("type").and_then(Value::as_str) {
                        Some("tool_use") => usable = true,
                        Some("text") if cb.get("text").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) => {
                            usable = true;
                        }
                        _ => {}
                    }
                }
            }
            Some("message_delta")
                if payload.pointer("/delta/stop_reason").and_then(Value::as_str) == Some("refusal") =>
            {
                no_retry_finish = true;
            }
            _ => {}
        },
        UpstreamFormat::Gemini | UpstreamFormat::Vertex | UpstreamFormat::Antigravity => {
            let inner = if upstream_fmt == UpstreamFormat::Antigravity {
                payload.get("response").unwrap_or(payload)
            } else {
                payload
            };
            if let Some(cand) = inner
                .get("candidates")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            {
                if let Some(reason) = cand.get("finishReason").and_then(Value::as_str)
                    && matches!(
                        reason.to_ascii_uppercase().as_str(),
                        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII"
                    )
                {
                    no_retry_finish = true;
                }
                if let Some(parts) = cand.pointer("/content/parts").and_then(Value::as_array) {
                    for part in parts {
                        if part.get("text").and_then(Value::as_str).is_some_and(|s| !s.is_empty())
                            || part.get("functionCall").is_some_and(Value::is_object)
                        {
                            usable = true;
                            break;
                        }
                    }
                }
            }
        }
        UpstreamFormat::OpenAiResponses => match payload.get("type").and_then(Value::as_str) {
            Some(
                "response.output_text.delta"
                | "response.function_call_arguments.delta"
                | "response.custom_tool_call_input.delta",
            ) => {
                if payload
                    .get("delta")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                {
                    usable = true;
                }
            }
            Some("response.output_text.done") => {
                if payload
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                {
                    usable = true;
                }
            }
            Some("response.output_item.added" | "response.output_item.done") => {
                if let Some(t) = payload.pointer("/item/type").and_then(Value::as_str)
                    && matches!(t, "function_call" | "custom_tool_call")
                {
                    usable = true;
                }
            }
            Some("response.incomplete")
                if payload
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    == Some("content_filter") =>
            {
                no_retry_finish = true;
            }
            _ => {}
        },
    }

    (usable, reasoning_only, no_retry_finish)
}

fn record_earliest_retry_after(slot: &mut Option<String>, candidate: &str) {
    match slot {
        Some(existing) if existing.as_str() <= candidate => {}
        _ => *slot = Some(candidate.to_string()),
    }
}

fn error_response_with_code(client: ClientFormat, status: u16, message: &str, code: Option<&str>) -> Response {
    let openai_type = if status == 429 {
        "rate_limit_error"
    } else if status >= 500 {
        "server_error"
    } else {
        "invalid_request_error"
    };
    let claude_type = if status == 429 {
        "rate_limit_error"
    } else if status == 400 {
        "invalid_request_error"
    } else {
        "api_error"
    };
    let body = match client {
        ClientFormat::Claude => json!({
            "type": "error",
            "error": { "type": claude_type, "message": message },
        }),
        ClientFormat::Responses => {
            let mut err = json!({
                "message": message,
                "type": if status == 429 { "rate_limit_error" } else if status >= 500 { "server_error" } else { "invalid_request_error" },
            });
            if let Some(c) = code {
                err["code"] = json!(c);
            }
            json!({ "error": err })
        }
        ClientFormat::OpenAi => {
            let mut err = json!({ "message": message, "type": openai_type });
            if let Some(c) = code {
                err["code"] = json!(c);
            }
            json!({ "error": err })
        }
        ClientFormat::Gemini => json!({
            "error": { "code": status, "message": message, "status": if status == 429 { "RESOURCE_EXHAUSTED" } else if status >= 500 { "INTERNAL" } else { "INVALID_ARGUMENT" } },
        }),
    };
    Response::new(Json(body)).with_status(status)
}

fn error_response(client: ClientFormat, status: u16, message: &str) -> Response {
    error_response_with_code(client, status, message, None)
}

struct StreamContext {
    upstream: UpstreamFormat,
    client: ClientFormat,
    model: String,
    requested_model: String,
    is_combo: bool,
    provider: String,
    connection_id: Option<String>,
    api_key_id: Option<String>,
    endpoint: String,
    started: std::time::Instant,
    renamed_tools: HashMap<String, String>,
    client_tools: Arc<claude_compat::ClientToolCatalog>,
    reasoning_alias_fields: bool,
    transparent_passthrough: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaudeBlockKind {
    Thinking,
    Text,
}

struct ClaudePendingTool {
    id: Option<String>,
    name: String,
    args: String,
}

struct SseState {
    id: String,
    created: i64,
    claude_started: bool,
    claude_block_started: bool,
    claude_block_index: usize,
    claude_active_block: Option<usize>,
    claude_active_kind: Option<ClaudeBlockKind>,
    claude_next_block_index: usize,
    claude_tool_blocks: HashMap<usize, usize>,
    claude_tool_ids: HashMap<String, usize>,
    claude_pending_tools: BTreeMap<usize, ClaudePendingTool>,
    claude_saw_tool_use: bool,
    claude_passthrough_tool_buffers: HashMap<usize, (String, String)>,
    openai_tool_indices: HashMap<usize, usize>,
    openai_next_tool_index: usize,
    openai_saw_tool_call: bool,
    responses_started: bool,
    responses_message_started: bool,
    responses_next_output_index: usize,
    responses_tool_blocks: HashMap<usize, ResponsesToolBlock>,
    responses_tool_ids: HashMap<String, usize>,
    finished: bool,
    saw_finish_reason: bool,
    upstream_done: bool,
    request_id: String,
    ttft_ms: Option<i64>,
    saw_text: bool,
    cached_tokens: i64,
    est_completion_bytes: usize,
}

struct ResponsesToolBlock {
    item_id: String,
    call_id: String,
    name: String,
    output_index: usize,
    args: String,
}

impl SseState {
    fn new() -> Self {
        Self {
            id: format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
            created: chrono::Utc::now().timestamp(),
            claude_started: false,
            claude_block_started: false,
            claude_block_index: 0,
            claude_active_block: None,
            claude_active_kind: None,
            claude_next_block_index: 0,
            claude_tool_blocks: HashMap::new(),
            claude_tool_ids: HashMap::new(),
            claude_pending_tools: BTreeMap::new(),
            claude_saw_tool_use: false,
            claude_passthrough_tool_buffers: HashMap::new(),
            openai_tool_indices: HashMap::new(),
            openai_next_tool_index: 0,
            openai_saw_tool_call: false,
            responses_started: false,
            responses_message_started: false,
            responses_next_output_index: 0,
            responses_tool_blocks: HashMap::new(),
            responses_tool_ids: HashMap::new(),
            finished: false,
            saw_finish_reason: false,
            upstream_done: false,
            request_id: uuid::Uuid::new_v4().to_string(),
            ttft_ms: None,
            saw_text: false,
            cached_tokens: 0,
            est_completion_bytes: 0,
        }
    }
}

fn tool_args_string(val: Option<&Value>) -> Option<String> {
    match val {
        Some(Value::String(s)) => Some(s.clone()),
        Some(v @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string(v).ok(),
        _ => None,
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

fn close_claude_active_block(state: &mut SseState, out: &mut Vec<String>) {
    if let Some(open_idx) = state.claude_active_block.take() {
        out.push(claude_event(
            "content_block_stop",
            json!({ "type": "content_block_stop", "index": open_idx }),
        ));
        state.claude_block_started = false;
        state.claude_active_kind = None;
    } else if state.claude_block_started {
        out.push(claude_event(
            "content_block_stop",
            json!({ "type": "content_block_stop", "index": state.claude_block_index }),
        ));
        state.claude_block_started = false;
        state.claude_active_kind = None;
    }
}

fn flush_claude_pending_tools(ctx: &StreamContext, state: &mut SseState, out: &mut Vec<String>) {
    if state.claude_pending_tools.is_empty() {
        return;
    }
    let pending_tools = std::mem::take(&mut state.claude_pending_tools);
    for (tc_index, pending) in pending_tools {
        let (resolved_name, _) = ctx.client_tools.resolve_tool_name(&pending.name);
        let id = claude_compat::sanitize_tool_use_id(pending.id.as_deref().unwrap_or(""), &state.id, tc_index);
        let block_idx = state.claude_next_block_index;
        state.claude_next_block_index += 1;
        state.claude_tool_blocks.insert(tc_index, block_idx);
        state.claude_tool_ids.insert(id.clone(), block_idx);
        state.claude_saw_tool_use = true;
        out.push(claude_event(
            "content_block_start",
            json!({
                "type": "content_block_start",
                "index": block_idx,
                "content_block": {
                    "type": "tool_use",
                    "id": id,
                    "name": resolved_name,
                    "input": {},
                },
            }),
        ));
        let normalized_args = ctx.client_tools.normalize_tool_args_json(&resolved_name, &pending.args);
        if !normalized_args.is_empty() {
            out.push(claude_event(
                "content_block_delta",
                json!({
                    "type": "content_block_delta",
                    "index": block_idx,
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": normalized_args,
                    },
                }),
            ));
        }
        out.push(claude_event(
            "content_block_stop",
            json!({ "type": "content_block_stop", "index": block_idx }),
        ));
    }
}

fn transform_line_with_state(
    ctx: &StreamContext,
    line: &str,
    state: &mut SseState,
    resp_state: &mut translator::ResponsesStreamState,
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
        if ctx.transparent_passthrough {
            if data == "[DONE]" {
                state.finished = true;
                state.upstream_done = true;
                return vec!["data: [DONE]\n\n".to_string()];
            }
            if let Ok(mut payload) = serde_json::from_str::<Value>(data) {
                if state.ttft_ms.is_none() {
                    state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                }
                if matches!(
                    payload.get("type").and_then(Value::as_str),
                    Some("message_stop" | "response.completed" | "response.failed" | "response.incomplete")
                ) {
                    state.finished = true;
                    state.upstream_done = true;
                }
                if payload
                    .get("choices")
                    .and_then(Value::as_array)
                    .and_then(|l| l.first())
                    .and_then(|c| c.get("finish_reason"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                    || payload
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                {
                    state.saw_finish_reason = true;
                }
                if let Some(usage) = payload
                    .get("usage")
                    .or_else(|| payload.get("response").and_then(|r| r.get("usage")))
                    .or_else(|| payload.get("message").and_then(|m| m.get("usage")))
                {
                    if let Some(p) = usage
                        .get("prompt_tokens")
                        .or_else(|| usage.get("input_tokens"))
                        .and_then(Value::as_i64)
                    {
                        *usage_prompt = p;
                    }
                    if let Some(c) = usage
                        .get("completion_tokens")
                        .or_else(|| usage.get("output_tokens"))
                        .and_then(Value::as_i64)
                    {
                        *usage_completion = c;
                    }
                    let cached = cached_tokens_from_usage(usage);
                    if cached > 0 {
                        state.cached_tokens = cached;
                        *usage_prompt = (*usage_prompt).max(cached);
                    }
                }
                if let Some(oa_delta) = payload
                    .get("choices")
                    .and_then(Value::as_array)
                    .and_then(|l| l.first())
                    .and_then(|c| c.get("delta"))
                    .and_then(Value::as_object)
                {
                    for key in ["content", "reasoning_content", "reasoning"] {
                        if let Some(s) = oa_delta.get(key).and_then(Value::as_str) {
                            state.est_completion_bytes += s.len();
                        }
                    }
                    if let Some(calls) = oa_delta.get("tool_calls").and_then(Value::as_array) {
                        for tc in calls {
                            if let Some(args) = tool_args_string(tc.get("function").and_then(|f| f.get("arguments"))) {
                                state.est_completion_bytes += args.len();
                            }
                        }
                    }
                } else if let Some(cl_delta) = payload.get("delta").and_then(Value::as_object) {
                    for key in ["text", "thinking", "partial_json"] {
                        if let Some(s) = cl_delta.get(key).and_then(Value::as_str) {
                            state.est_completion_bytes += s.len();
                        }
                    }
                } else if let Some(resp_delta) = payload.get("delta").and_then(Value::as_str) {
                    state.est_completion_bytes += resp_delta.len();
                }
                if !ctx.renamed_tools.is_empty() && opencode::restore_tool_names(&mut payload, &ctx.renamed_tools) {
                    return vec![format!("data: {payload}\n\n")];
                }
            }
            return vec![format!("data: {data}\n\n")];
        }
        if data == "[DONE]" {
            state.upstream_done = true;
            return finish_stream(ctx, state, *usage_prompt, *usage_completion);
        }
        let Ok(mut payload) = serde_json::from_str::<Value>(data) else {
            return Vec::new();
        };
        if !ctx.renamed_tools.is_empty() {
            opencode::restore_tool_names(&mut payload, &ctx.renamed_tools);
        }
        return match ctx.upstream {
            UpstreamFormat::OpenAi => transform_openai_payload(ctx, &payload, state, usage_prompt, usage_completion),
            UpstreamFormat::Claude => transform_claude_payload(ctx, &payload, state, usage_prompt, usage_completion),
            UpstreamFormat::Gemini | UpstreamFormat::Vertex => {
                transform_gemini_payload(ctx, &payload, state, usage_prompt, usage_completion)
            }
            UpstreamFormat::Antigravity => {
                let inner = payload.get("response").unwrap_or(&payload);
                transform_gemini_payload(ctx, inner, state, usage_prompt, usage_completion)
            }
            UpstreamFormat::OpenAiResponses => {
                if matches!(
                    payload.get("type").and_then(Value::as_str),
                    Some("response.completed" | "response.failed" | "response.incomplete")
                ) {
                    if let Some(u) = payload.get("response").and_then(|r| r.get("usage")) {
                        if let Some(p) = u.get("input_tokens").and_then(Value::as_i64) {
                            *usage_prompt = p;
                        }
                        if let Some(c) = u.get("output_tokens").and_then(Value::as_i64) {
                            *usage_completion = c;
                        }
                        let cached = cached_tokens_from_usage(u);
                        if cached > 0 {
                            state.cached_tokens = cached;
                            *usage_prompt = (*usage_prompt).max(cached);
                        }
                    }
                    state.saw_finish_reason = true;
                    state.upstream_done = true;
                    if ctx.client == ClientFormat::Responses {
                        state.finished = true;
                    }
                }
                if ctx.client == ClientFormat::Responses {
                    if let Some(d) = payload.get("delta").and_then(Value::as_str) {
                        state.est_completion_bytes += d.len();
                    }
                    return vec![format!("data: {payload}\n\n")];
                }
                match translator::responses_sse_payload_to_openai_chunk(&payload, &ctx.model, resp_state) {
                    Ok(Some(chunk)) => transform_openai_payload(ctx, &chunk, state, usage_prompt, usage_completion),
                    _ => Vec::new(),
                }
            }
            UpstreamFormat::Ollama | UpstreamFormat::Kiro => {
                transform_openai_payload(ctx, &payload, state, usage_prompt, usage_completion)
            }
        };
    }
    if ctx.transparent_passthrough {
        return vec![format!("{line}\n")];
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
        let cached = cached_tokens_from_usage(usage);
        if cached > 0 {
            state.cached_tokens = cached;
            *usage_prompt = (*usage_prompt).max(cached);
        }
    }
    let mut delta = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|c| c.get("delta"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    if ctx.reasoning_alias_fields
        && let Some(delta_obj) = delta.as_object_mut()
    {
        let missing_rc = delta_obj
            .get("reasoning_content")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty);
        if missing_rc
            && let Some(alias) = delta_obj
                .get("reasoning")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        {
            delta_obj.insert("reasoning_content".into(), json!(alias));
        }
    }
    if let Some(s) = delta.get("content").and_then(Value::as_str) {
        state.est_completion_bytes += s.len();
    }
    if let Some(s) = delta.get("reasoning_content").and_then(Value::as_str) {
        state.est_completion_bytes += s.len();
    }
    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
        for tc in calls {
            if let Some(args) = tool_args_string(tc.get("function").and_then(|f| f.get("arguments"))) {
                state.est_completion_bytes += args.len();
            }
        }
    }
    let finish = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if finish.is_some() {
        state.saw_finish_reason = true;
    }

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
            if let Some(calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) {
                for tc in calls.iter_mut() {
                    if let Some(fn_obj) = tc.get_mut("function").and_then(Value::as_object_mut)
                        && let Some(raw_args) = fn_obj.get("arguments")
                        && !raw_args.is_string()
                        && let Some(s) = tool_args_string(Some(raw_args))
                    {
                        fn_obj.insert("arguments".into(), json!(s));
                    }
                }
            }
            let mut out = Vec::new();
            let mut cleaned = json!({
                "id": state.id,
                "object": "chat.completion.chunk",
                "created": state.created,
                "model": ctx.model,
                "choices": [{
                    "index": 0,
                    "delta": delta,
                    "finish_reason": finish,
                }],
            });
            if let Some(usage) = payload.get("usage") {
                cleaned["usage"] = usage.clone();
            }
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
            if let Some(thinking) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                flush_claude_pending_tools(ctx, state, &mut out);
                if state.claude_active_kind != Some(ClaudeBlockKind::Thinking) {
                    close_claude_active_block(state, &mut out);
                    let block_idx = state.claude_next_block_index;
                    state.claude_next_block_index += 1;
                    state.claude_block_started = true;
                    state.claude_block_index = block_idx;
                    state.claude_active_block = Some(block_idx);
                    state.claude_active_kind = Some(ClaudeBlockKind::Thinking);
                    if state.ttft_ms.is_none() {
                        state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                    }
                    out.push(claude_event(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": block_idx,
                            "content_block": { "type": "thinking", "thinking": "" },
                        }),
                    ));
                }
                out.push(claude_event(
                    "content_block_delta",
                    json!({
                        "type": "content_block_delta",
                        "index": state.claude_block_index,
                        "delta": { "type": "thinking_delta", "thinking": thinking },
                    }),
                ));
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str)
                && !text.is_empty()
            {
                flush_claude_pending_tools(ctx, state, &mut out);
                if state.claude_active_kind != Some(ClaudeBlockKind::Text) {
                    close_claude_active_block(state, &mut out);
                    let block_idx = state.claude_next_block_index;
                    state.claude_next_block_index += 1;
                    state.claude_block_started = true;
                    state.claude_block_index = block_idx;
                    state.claude_active_block = Some(block_idx);
                    state.claude_active_kind = Some(ClaudeBlockKind::Text);
                    if state.ttft_ms.is_none() {
                        state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                    }
                    out.push(claude_event(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": block_idx,
                            "content_block": { "type": "text", "text": "" },
                        }),
                    ));
                }
                if state.claude_active_block == Some(state.claude_block_index) && state.claude_block_started {
                    state.saw_text = true;
                    out.push(claude_event(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": state.claude_block_index,
                            "delta": { "type": "text_delta", "text": text },
                        }),
                    ));
                }
            }
            if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                close_claude_active_block(state, &mut out);
                if ctx.client_tools.is_empty() {
                    for tc in tool_calls {
                        let tc_id = tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());
                        let tc_name = tc
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty());
                        let tc_index = if let Some(explicit) = tc.get("index").and_then(Value::as_u64) {
                            explicit as usize
                        } else if let Some(id) = tc_id
                            && let Some(&existing_block) = state.claude_tool_ids.get(id)
                        {
                            state
                                .claude_tool_blocks
                                .iter()
                                .find_map(|(&k, &v)| (v == existing_block).then_some(k))
                                .unwrap_or(0)
                        } else if (tc_id.is_some() || tc_name.is_some()) && !state.claude_tool_blocks.is_empty() {
                            state.claude_tool_blocks.keys().max().map_or(0, |m| m + 1)
                        } else {
                            state.claude_tool_blocks.keys().max().copied().unwrap_or(0)
                        };
                        let block_idx = if let Some(&existing) = state.claude_tool_blocks.get(&tc_index) {
                            existing
                        } else {
                            let new_idx = state.claude_next_block_index;
                            state.claude_next_block_index += 1;
                            state.claude_tool_blocks.insert(tc_index, new_idx);
                            state.claude_active_block = Some(new_idx);
                            state.claude_active_kind = None;
                            state.claude_saw_tool_use = true;
                            if state.ttft_ms.is_none() {
                                state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                            }
                            let id = claude_compat::sanitize_tool_use_id(tc_id.unwrap_or(""), &state.id, tc_index);
                            state.claude_tool_ids.insert(id.clone(), new_idx);
                            out.push(claude_event(
                                "content_block_start",
                                json!({
                                    "type": "content_block_start",
                                    "index": new_idx,
                                    "content_block": {
                                        "type": "tool_use",
                                        "id": id,
                                        "name": tc_name.unwrap_or(""),
                                        "input": {},
                                    },
                                }),
                            ));
                            new_idx
                        };
                        if let Some(args) = tool_args_string(tc.get("function").and_then(|f| f.get("arguments")))
                            .filter(|s| !s.is_empty())
                        {
                            out.push(claude_event(
                                "content_block_delta",
                                json!({
                                    "type": "content_block_delta",
                                    "index": block_idx,
                                    "delta": {
                                        "type": "input_json_delta",
                                        "partial_json": args,
                                    },
                                }),
                            ));
                        }
                    }
                } else {
                    for tc in tool_calls {
                        let tc_id = tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());
                        let tc_name = tc
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty());
                        let tc_index = if let Some(explicit) = tc.get("index").and_then(Value::as_u64) {
                            explicit as usize
                        } else if let Some(id) = tc_id
                            && let Some((&existing_idx, _)) = state
                                .claude_pending_tools
                                .iter()
                                .find(|(_, p)| p.id.as_deref() == Some(id))
                        {
                            existing_idx
                        } else if (tc_id.is_some() || tc_name.is_some()) && !state.claude_pending_tools.is_empty() {
                            state.claude_pending_tools.keys().max().map_or(0, |m| m + 1)
                        } else {
                            state.claude_pending_tools.keys().max().copied().unwrap_or(0)
                        };
                        if state.ttft_ms.is_none() {
                            state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                        }
                        state.claude_saw_tool_use = true;
                        let entry = state
                            .claude_pending_tools
                            .entry(tc_index)
                            .or_insert_with(|| ClaudePendingTool {
                                id: None,
                                name: String::new(),
                                args: String::new(),
                            });
                        if let Some(id) = tc_id
                            && entry.id.is_none()
                        {
                            entry.id = Some(id.to_string());
                        }
                        if let Some(name) = tc_name {
                            if entry.name.is_empty() {
                                entry.name = name.to_string();
                            } else if entry.name != name {
                                entry.name.push_str(name);
                            }
                        }
                        if let Some(args) = tool_args_string(tc.get("function").and_then(|f| f.get("arguments")))
                            .filter(|s| !s.is_empty())
                        {
                            entry.args.push_str(&args);
                        }
                    }
                }
            }
            if finish.is_some() {
                state.finished = true;
                close_claude_active_block(state, &mut out);
                flush_claude_pending_tools(ctx, state, &mut out);
                let stop_reason = match finish.as_deref() {
                    Some("length") => "max_tokens",
                    Some("tool_calls") => "tool_use",
                    _ if state.claude_saw_tool_use || !state.claude_tool_blocks.is_empty() => "tool_use",
                    _ => "end_turn",
                };
                let mut usage_obj = json!({ "output_tokens": *usage_completion });
                if *usage_prompt > 0 || state.cached_tokens > 0 {
                    usage_obj["input_tokens"] = json!((*usage_prompt).saturating_sub(state.cached_tokens));
                    if state.cached_tokens > 0 {
                        usage_obj["cache_read_input_tokens"] = json!(state.cached_tokens);
                    }
                }
                out.push(claude_event(
                    "message_delta",
                    json!({
                        "type": "message_delta",
                        "delta": { "stop_reason": stop_reason, "stop_sequence": null },
                        "usage": usage_obj,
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
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str)
                && !text.is_empty()
            {
                if !state.responses_message_started {
                    state.responses_message_started = true;
                    let output_index = state.responses_next_output_index;
                    state.responses_next_output_index += 1;
                    out.push(format!(
                        "data: {}\n\n",
                        json!({
                            "type": "response.output_item.added",
                            "output_index": output_index,
                            "item": {
                                "type": "message", "id": format!("msg_{}", state.id),
                                "status": "in_progress", "role": "assistant", "content": [],
                            }
                        })
                    ));
                }
                if state.ttft_ms.is_none() {
                    state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                }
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
            if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for tc in tool_calls {
                    let tc_id = tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());
                    let tc_name = tc
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());
                    let tc_index = if let Some(explicit) = tc.get("index").and_then(Value::as_u64) {
                        explicit as usize
                    } else if let Some(id) = tc_id
                        && let Some(&existing) = state.responses_tool_ids.get(id)
                    {
                        existing
                    } else if (tc_id.is_some() || tc_name.is_some()) && !state.responses_tool_blocks.is_empty() {
                        state.responses_tool_blocks.keys().max().map_or(0, |m| m + 1)
                    } else {
                        state.responses_tool_blocks.keys().max().copied().unwrap_or(0)
                    };
                    let (item_id, output_index) = if let Some(block) = state.responses_tool_blocks.get(&tc_index) {
                        (block.item_id.clone(), block.output_index)
                    } else {
                        let output_index = state.responses_next_output_index;
                        state.responses_next_output_index += 1;
                        let call_id = tc_id
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("call_{}_{tc_index}", state.id));
                        let item_id = format!("fc_{}_{tc_index}", state.id);
                        let name = tc_name.unwrap_or("").to_string();
                        state.responses_tool_ids.insert(call_id.clone(), tc_index);
                        if state.ttft_ms.is_none() {
                            state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                        }
                        out.push(format!(
                            "data: {}\n\n",
                            json!({
                                "type": "response.output_item.added",
                                "output_index": output_index,
                                "item": {
                                    "type": "function_call",
                                    "id": item_id,
                                    "call_id": call_id,
                                    "name": name,
                                    "arguments": "",
                                    "status": "in_progress",
                                }
                            })
                        ));
                        state.responses_tool_blocks.insert(
                            tc_index,
                            ResponsesToolBlock {
                                item_id: item_id.clone(),
                                call_id,
                                name,
                                output_index,
                                args: String::new(),
                            },
                        );
                        (item_id, output_index)
                    };
                    if let Some(args) =
                        tool_args_string(tc.get("function").and_then(|f| f.get("arguments"))).filter(|s| !s.is_empty())
                    {
                        if let Some(block) = state.responses_tool_blocks.get_mut(&tc_index) {
                            block.args.push_str(&args);
                        }
                        out.push(format!(
                            "data: {}\n\n",
                            json!({
                                "type": "response.function_call_arguments.delta",
                                "item_id": item_id,
                                "output_index": output_index,
                                "delta": args,
                            })
                        ));
                    }
                }
            }
            if finish.is_some() {
                state.finished = true;
                let mut sorted_blocks: Vec<&ResponsesToolBlock> = state.responses_tool_blocks.values().collect();
                sorted_blocks.sort_by_key(|b| b.output_index);
                for block in sorted_blocks {
                    out.push(format!(
                        "data: {}\n\n",
                        json!({
                            "type": "response.output_item.done",
                            "output_index": block.output_index,
                            "item": {
                                "type": "function_call",
                                "id": block.item_id,
                                "call_id": block.call_id,
                                "name": block.name,
                                "arguments": if block.args.is_empty() { "{}" } else { &block.args },
                                "status": "completed",
                            }
                        })
                    ));
                }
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
                    state.est_completion_bytes += text.len();
                    vec![gemini_chunk(&ctx.model, text, None)]
                }
            }
            "message_delta" => {
                let stop_reason = payload
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                if stop_reason.is_some() {
                    state.saw_finish_reason = true;
                }
                let mapped = match stop_reason {
                    Some("max_tokens") => "MAX_TOKENS",
                    _ => "STOP",
                };
                vec![gemini_chunk(&ctx.model, "", Some(mapped))]
            }
            "message_stop" => {
                state.finished = true;
                state.upstream_done = true;
                Vec::new()
            }
            "error" => vec![format!("data: {payload}\n\n")],
            _ => Vec::new(),
        };
    }
    match event_type {
        "message_start" => {
            if let Some(usage) = payload.get("message").and_then(|m| m.get("usage")) {
                if let Some(input) = prompt_tokens_from_claude(usage) {
                    *usage_prompt = input;
                }
                let cached = cached_tokens_from_usage(usage);
                if cached > 0 {
                    state.cached_tokens = cached;
                }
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
                state.claude_started = true;
                return vec![claude_event("message_start", payload.clone())];
            }
            Vec::new()
        }
        "content_block_start" => {
            if ctx.client == ClientFormat::Claude {
                let block_idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                state.claude_active_block = Some(block_idx);
                if !ctx.client_tools.is_empty()
                    && let Some(block) = payload.get("content_block").and_then(Value::as_object)
                    && block.get("type").and_then(Value::as_str) == Some("tool_use")
                {
                    let mut rewritten = payload.clone();
                    if let Some(rb) = rewritten.get_mut("content_block").and_then(Value::as_object_mut) {
                        let raw_name = rb.get("name").and_then(Value::as_str).unwrap_or("");
                        let (resolved_name, _) = ctx.client_tools.resolve_tool_name(raw_name);
                        rb.insert("name".into(), json!(resolved_name));
                        let raw_id = rb.get("id").and_then(Value::as_str).unwrap_or("");
                        let sanitized_id = claude_compat::sanitize_tool_use_id(raw_id, &state.id, block_idx);
                        rb.insert("id".into(), json!(sanitized_id));
                        if let Some(input) = rb.get_mut("input")
                            && input.as_object().is_some_and(|m| !m.is_empty())
                        {
                            ctx.client_tools.normalize_tool_input(&resolved_name, input);
                        }
                        state
                            .claude_passthrough_tool_buffers
                            .insert(block_idx, (resolved_name, String::new()));
                    }
                    state.claude_saw_tool_use = true;
                    return vec![claude_event(event_type, rewritten)];
                }
                return vec![claude_event(event_type, payload.clone())];
            }
            if matches!(ctx.client, ClientFormat::OpenAi | ClientFormat::Responses)
                && let Some(block) = payload.get("content_block").and_then(Value::as_object)
                && block.get("type").and_then(Value::as_str) == Some("tool_use")
            {
                let block_idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let tc_index = state.openai_next_tool_index;
                state.openai_next_tool_index += 1;
                state.openai_tool_indices.insert(block_idx, tc_index);
                state.openai_saw_tool_call = true;
                if state.ttft_ms.is_none() {
                    state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
                }
                let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                let initial_args = block
                    .get("input")
                    .and_then(Value::as_object)
                    .filter(|m| !m.is_empty())
                    .and_then(|m| serde_json::to_string(m).ok())
                    .unwrap_or_default();
                let chunk = json!({
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{
                                "index": tc_index,
                                "id": id,
                                "type": "function",
                                "function": { "name": name, "arguments": initial_args },
                            }]
                        },
                        "finish_reason": null,
                    }]
                });
                return transform_openai_payload(ctx, &chunk, state, usage_prompt, usage_completion);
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
                        ClientFormat::Claude => {
                            state.est_completion_bytes += text.len();
                            return vec![claude_event("content_block_delta", payload.clone())];
                        }
                        ClientFormat::OpenAi | ClientFormat::Responses => {
                            let chunk = json!({
                                "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": null }]
                            });
                            return transform_openai_payload(ctx, &chunk, state, usage_prompt, usage_completion);
                        }
                        ClientFormat::Gemini => unreachable!(),
                    }
                }
                Some("input_json_delta") if matches!(ctx.client, ClientFormat::OpenAi | ClientFormat::Responses) => {
                    let partial = delta.get("partial_json").and_then(Value::as_str).unwrap_or("");
                    if partial.is_empty() {
                        return Vec::new();
                    }
                    let block_idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let tc_index = state
                        .openai_tool_indices
                        .get(&block_idx)
                        .copied()
                        .unwrap_or_else(|| state.openai_next_tool_index.saturating_sub(1));
                    let chunk = json!({
                        "choices": [{
                            "index": 0,
                            "delta": {
                                "tool_calls": [{
                                    "index": tc_index,
                                    "function": { "arguments": partial },
                                }]
                            },
                            "finish_reason": null,
                        }]
                    });
                    return transform_openai_payload(ctx, &chunk, state, usage_prompt, usage_completion);
                }
                Some("thinking_delta") if ctx.client == ClientFormat::OpenAi => {
                    let thinking = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
                    if !thinking.is_empty() {
                        state.est_completion_bytes += thinking.len();
                        return vec![openai_chunk(
                            state,
                            &ctx.model,
                            json!({ "reasoning_content": thinking }),
                            None,
                        )];
                    }
                }
                _ => {
                    if ctx.client == ClientFormat::Claude {
                        if let Some(s) = delta.get("text").and_then(Value::as_str) {
                            state.est_completion_bytes += s.len();
                        }
                        if let Some(s) = delta.get("thinking").and_then(Value::as_str) {
                            state.est_completion_bytes += s.len();
                        }
                        if let Some(s) = delta.get("partial_json").and_then(Value::as_str) {
                            state.est_completion_bytes += s.len();
                            let block_idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                            if delta.get("type").and_then(Value::as_str) == Some("input_json_delta")
                                && let Some((_, buf)) = state.claude_passthrough_tool_buffers.get_mut(&block_idx)
                            {
                                buf.push_str(s);
                                return Vec::new();
                            }
                        }
                        return vec![claude_event("content_block_delta", payload.clone())];
                    }
                }
            }
            Vec::new()
        }
        "content_block_stop" => {
            if ctx.client == ClientFormat::Claude {
                let block_idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                state.claude_active_block = None;
                state.claude_block_started = false;
                state.claude_active_kind = None;
                if let Some((resolved_name, raw_args)) = state.claude_passthrough_tool_buffers.remove(&block_idx) {
                    let mut out = Vec::new();
                    let normalized_args = ctx.client_tools.normalize_tool_args_json(&resolved_name, &raw_args);
                    if !normalized_args.is_empty() {
                        out.push(claude_event(
                            "content_block_delta",
                            json!({
                                "type": "content_block_delta",
                                "index": block_idx,
                                "delta": {
                                    "type": "input_json_delta",
                                    "partial_json": normalized_args,
                                },
                            }),
                        ));
                    }
                    out.push(claude_event(event_type, payload.clone()));
                    return out;
                }
                return vec![claude_event(event_type, payload.clone())];
            }
            Vec::new()
        }
        "ping" => {
            if ctx.client == ClientFormat::Claude {
                return vec![claude_event(event_type, payload.clone())];
            }
            Vec::new()
        }
        "message_delta" => {
            if let Some(usage) = payload.get("usage") {
                if let Some(output) = usage.get("output_tokens").and_then(Value::as_i64) {
                    *usage_completion = output;
                }
                if let Some(input) = prompt_tokens_from_claude(usage) {
                    *usage_prompt = input;
                }
                let cached = cached_tokens_from_usage(usage);
                if cached > 0 {
                    state.cached_tokens = cached;
                }
            }
            if payload
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            {
                state.saw_finish_reason = true;
            }
            match ctx.client {
                ClientFormat::Claude => vec![claude_event("message_delta", payload.clone())],
                ClientFormat::OpenAi | ClientFormat::Responses => {
                    let stop_reason = payload
                        .get("delta")
                        .and_then(|d| d.get("stop_reason"))
                        .and_then(Value::as_str);
                    let finish = match stop_reason {
                        Some("max_tokens") => "length",
                        Some("tool_use") => "tool_calls",
                        _ if state.openai_saw_tool_call => "tool_calls",
                        _ => "stop",
                    };
                    let chunk = json!({
                        "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }]
                    });
                    transform_openai_payload(ctx, &chunk, state, usage_prompt, usage_completion)
                }
                ClientFormat::Gemini => unreachable!(),
            }
        }
        "message_stop" => {
            state.upstream_done = true;
            if ctx.client == ClientFormat::Claude {
                state.finished = true;
                return vec![claude_event("message_stop", payload.clone())];
            }
            finish_stream(ctx, state, *usage_prompt, *usage_completion)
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
        let cached = usage
            .get("cachedContentTokenCount")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if cached > 0 {
            state.cached_tokens = cached;
            *usage_prompt = (*usage_prompt).max(cached);
        }
    }
    let candidate = payload
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    if let Some(parts) = candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let is_thought = part.get("thought").and_then(Value::as_bool).unwrap_or(false);
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                if is_thought {
                    reasoning.push_str(t);
                } else {
                    text.push_str(t);
                }
            }
            if let Some(call) = part.get("functionCall") {
                let tc_index = state.openai_next_tool_index;
                state.openai_next_tool_index += 1;
                state.openai_saw_tool_call = true;
                let args = tool_args_string(call.get("args")).unwrap_or_else(|| "{}".to_string());
                tool_calls.push(json!({
                    "index": tc_index,
                    "id": format!("call_{}_{tc_index}", state.id),
                    "type": "function",
                    "function": {
                        "name": call.get("name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": args,
                    }
                }));
            }
        }
    }
    let finish = candidate
        .get("finishReason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    if finish.is_some() {
        state.saw_finish_reason = true;
    }

    if ctx.client == ClientFormat::Gemini {
        state.est_completion_bytes += text.len() + reasoning.len();
        let mut out = Vec::new();
        let mapped = finish.map(|reason| match reason {
            "MAX_TOKENS" => "MAX_TOKENS",
            "SAFETY" => "SAFETY",
            _ => "STOP",
        });
        if !text.is_empty() || !tool_calls.is_empty() || mapped.is_some() {
            if state.ttft_ms.is_none() && (!text.is_empty() || !tool_calls.is_empty()) {
                state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
            }
            if mapped.is_some() {
                state.finished = true;
            }
            let parts = candidate
                .get("content")
                .and_then(|c| c.get("parts"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let mut cand = json!({
                "content": { "role": "model", "parts": parts },
                "index": 0,
            });
            if let Some(r) = mapped {
                cand["finishReason"] = json!(r);
            }
            let chunk = json!({ "candidates": [cand], "modelVersion": ctx.model });
            out.push(format!("data: {chunk}\n\n"));
        }
        return out;
    }

    let mut delta = serde_json::Map::new();
    if !text.is_empty() {
        delta.insert("role".into(), json!("assistant"));
        delta.insert("content".into(), json!(text));
    }
    if !reasoning.is_empty() {
        delta.insert("reasoning_content".into(), json!(reasoning));
    }
    if !tool_calls.is_empty() {
        delta.insert("tool_calls".into(), Value::Array(tool_calls));
    }
    let mapped_finish = finish.map(|reason| match reason {
        "MAX_TOKENS" => "length",
        "SAFETY" => "content_filter",
        _ if state.openai_saw_tool_call => "tool_calls",
        _ => "stop",
    });
    if delta.is_empty() && mapped_finish.is_none() {
        return Vec::new();
    }
    if state.ttft_ms.is_none() && (!text.is_empty() || state.openai_saw_tool_call) {
        state.ttft_ms = Some(ctx.started.elapsed().as_millis() as i64);
    }
    let mut chunk = json!({
        "choices": [{
            "index": 0,
            "delta": Value::Object(delta),
            "finish_reason": mapped_finish,
        }]
    });
    if *usage_prompt > 0 || *usage_completion > 0 {
        chunk["usage"] = json!({
            "prompt_tokens": *usage_prompt,
            "completion_tokens": *usage_completion,
            "total_tokens": *usage_prompt + *usage_completion,
        });
    }
    transform_openai_payload(ctx, &chunk, state, usage_prompt, usage_completion)
}

fn finish_stream(ctx: &StreamContext, state: &mut SseState, usage_prompt: i64, usage_completion: i64) -> Vec<String> {
    if state.finished {
        return Vec::new();
    }
    state.finished = true;
    if ctx.transparent_passthrough {
        return Vec::new();
    }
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
                            "usage": { "input_tokens": usage_prompt, "output_tokens": 0 },
                        },
                    }),
                ));
            }
            close_claude_active_block(state, &mut out);
            flush_claude_pending_tools(ctx, state, &mut out);
            if !state.saw_finish_reason {
                let stop_reason = if state.claude_saw_tool_use || !state.claude_tool_blocks.is_empty() {
                    "tool_use"
                } else {
                    "end_turn"
                };
                out.push(claude_event(
                    "message_delta",
                    json!({
                        "type": "message_delta",
                        "delta": { "stop_reason": stop_reason, "stop_sequence": null },
                        "usage": { "output_tokens": usage_completion },
                    }),
                ));
            }
            out.push(claude_event("message_stop", json!({ "type": "message_stop" })));
            out
        }
        ClientFormat::Responses => {
            let mut out = Vec::new();
            let mut sorted_blocks: Vec<&ResponsesToolBlock> = state.responses_tool_blocks.values().collect();
            sorted_blocks.sort_by_key(|b| b.output_index);
            for block in sorted_blocks {
                out.push(format!(
                    "data: {}\n\n",
                    json!({
                        "type": "response.output_item.done",
                        "output_index": block.output_index,
                        "item": {
                            "type": "function_call",
                            "id": block.item_id,
                            "call_id": block.call_id,
                            "name": block.name,
                            "arguments": if block.args.is_empty() { "{}" } else { &block.args },
                            "status": "completed",
                        }
                    })
                ));
            }
            out.push(format!(
                "data: {}\n\n",
                json!({
                    "type": "response.completed",
                    "response": {
                        "id": state.id, "object": "response", "status": "completed",
                        "model": ctx.model,
                        "usage": {
                            "input_tokens": usage_prompt,
                            "output_tokens": usage_completion,
                            "total_tokens": usage_prompt + usage_completion,
                        },
                    }
                })
            ));
            out
        }
        ClientFormat::Gemini => Vec::new(),
    }
}

fn parse_pricing_rate(value: Option<&Value>, per_1m: bool) -> f64 {
    let raw = match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    };
    if !raw.is_finite() || raw <= 0.0 {
        return 0.0;
    }
    if per_1m { raw / 1_000_000.0 } else { raw }
}

fn rates_from_pricing_object(pricing: &serde_json::Map<String, Value>) -> Option<(f64, f64)> {
    if pricing.contains_key("prompt") || pricing.contains_key("completion") {
        let input = parse_pricing_rate(pricing.get("prompt"), false);
        let output = parse_pricing_rate(pricing.get("completion"), false);
        return Some((input, output));
    }
    if pricing.contains_key("inputPer1M") || pricing.contains_key("outputPer1M") {
        let input = parse_pricing_rate(pricing.get("inputPer1M"), true);
        let output = parse_pricing_rate(pricing.get("outputPer1M"), true);
        return Some((input, output));
    }
    if pricing.contains_key("input") || pricing.contains_key("output") {
        let raw_in = parse_pricing_rate(pricing.get("input"), false);
        let raw_out = parse_pricing_rate(pricing.get("output"), false);
        let is_per_1m = raw_in > 0.01 || raw_out > 0.01;
        return Some(if is_per_1m {
            (raw_in / 1_000_000.0, raw_out / 1_000_000.0)
        } else {
            (raw_in, raw_out)
        });
    }
    None
}

async fn estimate_request_cost(
    provider_alias: &str,
    model_id: &str,
    prompt_tokens: i64,
    completion_tokens: i64,
) -> f64 {
    let full_key = format!("{provider_alias}/{model_id}");
    if let Ok(stored) = settings::read().await
        && let Some(overrides) = stored.get("customPricing").and_then(Value::as_object)
        && let Some(pricing) = overrides
            .get(&full_key)
            .or_else(|| overrides.get(model_id))
            .and_then(Value::as_object)
        && let Some((in_rate, out_rate)) = rates_from_pricing_object(pricing)
    {
        return (prompt_tokens.max(0) as f64 * in_rate + completion_tokens.max(0) as f64 * out_rate).max(0.0);
    }
    if let Some(entry) = providers::find(provider_alias) {
        let models = crate::services::gateway::model_catalog::models_or_seed(entry).await;
        if let Some(pricing) = models
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == Some(model_id))
            .and_then(|m| m.get("pricing"))
            .and_then(Value::as_object)
            && let Some((in_rate, out_rate)) = rates_from_pricing_object(pricing)
        {
            return (prompt_tokens.max(0) as f64 * in_rate + completion_tokens.max(0) as f64 * out_rate).max(0.0);
        }
    }
    0.0
}

pub fn shared_client() -> Arc<reqwest::Client> {
    static CLIENT: std::sync::OnceLock<Arc<reqwest::Client>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let client = reqwest::Client::builder()
                .no_proxy()
                .connect_timeout(std::time::Duration::from_secs(15))
                .timeout(std::time::Duration::from_secs(300))
                .build()
                .unwrap_or_default();
            Arc::new(client)
        })
        .clone()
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
    let key_record = match authorize(&request).await {
        Ok(record) => record,
        Err(response) => return Ok(response),
    };
    let Some(model_str) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(error_response(ClientFormat::OpenAi, 400, "Missing model"));
    };
    if let Some(record) = &key_record
        && !model_allowed(record, &model_str)
    {
        return Ok(error_response(
            ClientFormat::OpenAi,
            403,
            "Model is not allowed for this API key.",
        ));
    }
    if let Some(record) = &key_record
        && let Some(key_id) = record.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())
    {
        let _ = api_keys::add_usage(key_id, 0, 1).await;
    }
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
        let proxy_client = match super::proxy::build_http_client_for_resolution(upstream.proxy.as_ref(), None) {
            Ok(c) if upstream.proxy.is_some() => c,
            _ => (*shared_client()).clone(),
        };
        let mut passthrough_headers = upstream.headers;
        let passthrough_url = match upstream.proxy.as_ref() {
            Some(p) if p.is_serverless_relay() => match p.rewrite_request_for_relay(&url, &mut passthrough_headers) {
                Ok(u) => u,
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            },
            _ => url,
        };
        match proxy_client
            .post(&passthrough_url)
            .headers(passthrough_headers)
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

fn default_probe_model(connection: &Value, provider_alias: &str) -> String {
    if let Some(m) = connection
        .get("providerSpecificData")
        .and_then(|d| d.get("defaultModel").or_else(|| d.get("model")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return m.to_string();
    }
    if let Some(entry) = providers::find(provider_alias)
        && let Some(first) = providers::models(entry).first()
    {
        if let Some(id) = first.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return id.to_string();
        }
        if let Some(s) = first.as_str().filter(|s| !s.is_empty()) {
            return s.to_string();
        }
    }
    "gpt-4o-mini".to_string()
}

fn classify_probe_status(status: u16) -> &'static str {
    match status {
        401 | 403 => "auth_error",
        429 => "rate_limited",
        404 => "model_not_found",
        400 | 422 => "bad_request",
        500..=599 => "upstream_error",
        _ => "error",
    }
}

fn extract_probe_error(raw: &str, status: u16) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(raw)
        && let Some(msg) = parsed
            .pointer("/error/message")
            .or_else(|| parsed.get("message"))
            .or_else(|| parsed.get("error").filter(|v| v.is_string()))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    {
        return msg.trim().chars().take(240).collect();
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        format!("Upstream returned HTTP {status}")
    } else {
        trimmed.chars().take(240).collect()
    }
}

async fn persist_probe_status(connection_id: &str, valid: bool, error: Option<&str>) {
    if connection_id.is_empty() {
        return;
    }
    let now = crate::services::storage::now_iso();
    let patch = if valid {
        json!({
            "testStatus": "active",
            "lastError": Value::Null,
            "lastErrorAt": Value::Null,
            "lastTestedAt": now,
        })
    } else {
        json!({
            "testStatus": "error",
            "lastError": error.unwrap_or("Test failed"),
            "lastErrorAt": now,
            "lastTestedAt": now,
        })
    };
    let _ = crate::services::storage::providers::update(connection_id, &patch).await;
}

fn random_probe_prompt() -> String {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    let idx = (bytes[0] as usize) % 10;
    let a = (bytes[1] % 9) + 1;
    let b = (bytes[2] % 9) + 1;
    let code = format!("{:02x}{:02x}", bytes[3], bytes[4]);
    match idx {
        0 => format!("What is {a} + {b}? Reply with just the number."),
        1 => format!("Repeat this code: {code}"),
        2 => format!("Confirm check {code} in one word."),
        3 => "Reply with a single word: OK.".to_string(),
        4 => "Say hello in one word.".to_string(),
        5 => "Respond with ready.".to_string(),
        6 => "Name one primary color.".to_string(),
        7 => "What comes after Tuesday? One word.".to_string(),
        8 => "What is the opposite of hot? One word.".to_string(),
        _ => format!("Echo {a}-{b} briefly."),
    }
}

fn random_probe_max_tokens() -> u64 {
    let b = uuid::Uuid::new_v4().as_bytes()[0];
    16 + (b % 17) as u64
}

fn extract_usage_from_value(v: &Value) -> (i64, i64, i64) {
    let mut prompt = 0i64;
    let mut completion = 0i64;
    let mut cached = 0i64;

    let (op, oc) = usage_from_openai(v);
    let ocached = cached_tokens_from_openai(v);
    prompt = prompt.max(op);
    completion = completion.max(oc);
    cached = cached.max(ocached);

    for usage in [
        v.get("usage"),
        v.get("response").and_then(|r| r.get("usage")),
        v.get("message").and_then(|m| m.get("usage")),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(p) = prompt_tokens_from_claude(usage) {
            prompt = prompt.max(p);
        }
        if let Some(p) = usage.get("input_tokens").and_then(Value::as_i64) {
            prompt = prompt.max(p);
        }
        if let Some(c) = usage.get("output_tokens").and_then(Value::as_i64) {
            completion = completion.max(c);
        }
        cached = cached.max(cached_tokens_from_usage(usage));
    }

    for meta in [
        v.get("usageMetadata"),
        v.get("response").and_then(|r| r.get("usageMetadata")),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(p) = meta.get("promptTokenCount").and_then(Value::as_i64) {
            prompt = prompt.max(p);
        }
        if let Some(c) = meta.get("candidatesTokenCount").and_then(Value::as_i64) {
            completion = completion.max(c);
        }
        if let Some(c) = meta.get("cachedContentTokenCount").and_then(Value::as_i64) {
            cached = cached.max(c);
        }
    }

    (prompt, completion, cached)
}

fn extract_probe_usage(raw: &str) -> (i64, i64, i64) {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return extract_usage_from_value(&v);
    }
    let mut prompt = 0i64;
    let mut completion = 0i64;
    let mut cached = 0i64;
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(payload) {
            let (p, c, ca) = extract_usage_from_value(&v);
            prompt = prompt.max(p);
            completion = completion.max(c);
            cached = cached.max(ca);
        }
    }
    (prompt, completion, cached)
}

#[allow(clippy::too_many_arguments)]
async fn record_probe_usage(
    provider_alias: &str,
    model_id: &str,
    model_ref: &str,
    connection_id: Option<&str>,
    endpoint: &str,
    status: &str,
    latency_ms: i64,
    prompt_tokens: i64,
    completion_tokens: i64,
    cached_tokens: i64,
    request_body: &Value,
    response_body: Value,
) {
    let request_id = uuid::Uuid::new_v4().to_string();
    let cost = if status == "success" {
        estimate_request_cost(provider_alias, model_id, prompt_tokens, completion_tokens).await
    } else {
        0.0
    };
    let meta = json!({ "probe": true }).to_string();
    let _ = usage::record(&usage::UsageEntry {
        provider: provider_alias,
        model: model_id,
        requested_model: Some(model_ref),
        is_combo: false,
        connection_id,
        api_key: None,
        endpoint,
        prompt_tokens,
        completion_tokens,
        cached_tokens,
        cost,
        status,
        request_id: &request_id,
        latency_ms: Some(latency_ms),
        ttft_ms: None,
        cached: cached_tokens > 0,
        meta: Some(&meta),
    })
    .await;
    let _ = crate::services::storage::observability::insert_request_detail(&json!({
        "id": request_id,
        "provider": provider_alias,
        "model": model_id,
        "connectionId": connection_id,
        "status": status,
        "endpoint": endpoint,
        "client": "probe",
        "promptTokens": prompt_tokens,
        "completionTokens": completion_tokens,
        "latencyMs": latency_ms,
        "request": request_body,
        "response": response_body,
    }))
    .await;
    let prov_upper = provider_alias.to_ascii_uppercase();
    let icon = if status == "success" { "✓" } else { "✗" };
    crate::services::console_log::push(format!(
        "[INFO] [TEST] {prov_upper} | {model_id} | {icon} {status} {latency_ms}ms · IN {prompt_tokens} · OUT {completion_tokens}"
    ));
}

/// Probe a stored provider connection using the exact same upstream URL, auth headers,
/// proxy resolution, OAuth refresh, and request body translation as real client traffic.
pub async fn probe_connection(connection: &Value, model_override: Option<&str>) -> Value {
    probe_connection_with_endpoint(connection, model_override, "/api/providers/test").await
}

/// Probe a stored provider connection and record the attempt in usage history & live logs
/// under the given `endpoint` label (e.g. `"/api/models/test"`).
pub async fn probe_connection_with_endpoint(connection: &Value, model_override: Option<&str>, endpoint: &str) -> Value {
    let started = std::time::Instant::now();
    let connection_id = connection.get("id").and_then(Value::as_str).unwrap_or("");
    let connection_name = connection
        .get("name")
        .or_else(|| connection.get("email"))
        .or_else(|| connection.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("Connection");
    let provider_alias = connection.get("provider").and_then(Value::as_str).unwrap_or("");
    if let Some(entry) = providers::find(provider_alias)
        && let Some(kinds) = entry.get("serviceKinds").and_then(Value::as_array)
        && !kinds.is_empty()
        && !kinds.iter().any(|k| k.as_str() == Some("llm"))
    {
        return super::media::probe_connection_media(connection, model_override).await;
    }
    let auth_type = connection.get("authType").and_then(Value::as_str).unwrap_or("apikey");
    let model_id = model_override
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_probe_model(connection, provider_alias));

    let make_err = |status_code: u16, diag_type: &str, msg: String, latency_ms: u64| {
        json!({
            "connectionId": connection_id,
            "connectionName": connection_name,
            "provider": provider_alias,
            "authType": auth_type,
            "model": model_id,
            "valid": false,
            "ok": false,
            "statusCode": status_code,
            "latencyMs": latency_ms,
            "error": msg,
            "diagnosis": {
                "type": diag_type,
                "message": msg,
            },
        })
    };

    if provider_alias.is_empty() {
        let err = "Missing provider on connection".to_string();
        persist_probe_status(connection_id, false, Some(&err)).await;
        return make_err(0, "config_error", err, started.elapsed().as_millis() as u64);
    }

    let model_ref = format!("{provider_alias}/{model_id}");
    let target = resolve_single(&model_ref).await.into_iter().next().unwrap_or_else(|| {
        let entry = providers::find(provider_alias);
        let upstream_model = entry
            .map(|e| providers::upstream_model_id(e, &model_id))
            .unwrap_or_else(|| model_id.clone());
        Target {
            provider_alias: provider_alias.to_string(),
            provider_entry: entry,
            model_id: model_id.clone(),
            is_combo: false,
            upstream_model,
            node_provider_id: None,
            node_base_url: None,
            node_format: None,
            node_headers: None,
        }
    });

    let downstream = opencode::DownstreamHeaders::default();
    let Some(mut upstream) =
        build_upstream_for_connection(&target, Some(connection.clone()), false, &[], &downstream).await
    else {
        let err = "Missing credentials for provider connection".to_string();
        persist_probe_status(connection_id, false, Some(&err)).await;
        return make_err(0, "auth_error", err, started.elapsed().as_millis() as u64);
    };

    let probe_input = json!({
        "model": model_ref,
        "messages": [{ "role": "user", "content": random_probe_prompt() }],
        "max_tokens": random_probe_max_tokens(),
        "stream": false,
    });
    let (upstream_body, _) = build_upstream_body(
        upstream.format,
        ClientFormat::OpenAi,
        &probe_input,
        &target,
        upstream.force_stream,
        upstream.connection.as_ref(),
        &upstream.provider_id,
        &downstream,
    );

    let client_http = match super::proxy::build_http_client_for_resolution(
        upstream.proxy.as_ref(),
        Some(std::time::Duration::from_secs(20)),
    ) {
        Ok(c) => c,
        Err(err) => {
            persist_probe_status(connection_id, false, Some(&err)).await;
            return make_err(0, "proxy_error", err, started.elapsed().as_millis() as u64);
        }
    };

    let mut refreshed_once = false;
    let mut current_url = upstream.url.clone();
    loop {
        let mut req_headers = upstream.headers.clone();
        if upstream.format == UpstreamFormat::Kiro
            && let Some(conn) = upstream.connection.as_ref()
            && let Some(secret) = connection_secret(conn)
        {
            req_headers = kiro::build_kiro_headers(conn, &secret, &current_url);
        }

        let (effective_url, bun_proxy_url) = match upstream.proxy.as_ref() {
            Some(p) if p.is_serverless_relay() => match p.rewrite_request_for_relay(&current_url, &mut req_headers) {
                Ok(relay_url) => (relay_url, None),
                Err(err) => {
                    persist_probe_status(connection_id, false, Some(&err)).await;
                    return make_err(0, "proxy_error", err, started.elapsed().as_millis() as u64);
                }
            },
            _ => (current_url.clone(), upstream.proxy_url()),
        };

        let send_res = if upstream.use_bun_transport {
            opencode::send_via_bun(&effective_url, &req_headers, &upstream_body, bun_proxy_url, None)
                .await
                .map(|r| UpstreamResponse::Bun(Box::new(r)))
        } else {
            client_http
                .post(&effective_url)
                .headers(req_headers)
                .json(&upstream_body)
                .send()
                .await
                .map(UpstreamResponse::Reqwest)
                .map_err(|e| e.to_string())
        };

        let latency_ms = started.elapsed().as_millis() as u64;
        let conn_id_opt = upstream
            .connection_id
            .as_deref()
            .or((!connection_id.is_empty()).then_some(connection_id));
        match send_res {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if status == 401
                    && !refreshed_once
                    && let Some(current_conn) = upstream.connection.clone()
                    && let Some(refreshed) = oauth_refresh::refresh_if_needed(
                        &upstream.provider_id,
                        target.provider_entry,
                        &current_conn,
                        true,
                        upstream.proxy.as_ref(),
                    )
                    .await
                    && let Some(rebuilt) =
                        build_upstream_for_connection(&target, Some(refreshed), false, &[], &downstream).await
                {
                    refreshed_once = true;
                    current_url = rebuilt.url.clone();
                    upstream = rebuilt;
                    continue;
                }
                let raw = resp.text().await;
                if (200..300).contains(&status) {
                    let (prompt_tokens, completion_tokens, cached_tokens) = extract_probe_usage(&raw);
                    let resp_json = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| {
                        let snippet: String = raw.chars().take(1024).collect();
                        json!({ "statusCode": status, "body": snippet })
                    });
                    record_probe_usage(
                        provider_alias,
                        &model_id,
                        &model_ref,
                        conn_id_opt,
                        endpoint,
                        "success",
                        latency_ms as i64,
                        prompt_tokens,
                        completion_tokens,
                        cached_tokens,
                        &upstream_body,
                        resp_json,
                    )
                    .await;
                    persist_probe_status(connection_id, true, None).await;
                    return json!({
                        "connectionId": connection_id,
                        "connectionName": connection_name,
                        "provider": provider_alias,
                        "authType": auth_type,
                        "model": model_id,
                        "valid": true,
                        "ok": true,
                        "statusCode": status,
                        "latencyMs": latency_ms,
                        "error": Value::Null,
                        "diagnosis": Value::Null,
                    });
                }
                let err = extract_probe_error(&raw, status);
                let diag = classify_probe_status(status);
                let resp_json = json!({
                    "statusCode": status,
                    "error": err,
                });
                record_probe_usage(
                    provider_alias,
                    &model_id,
                    &model_ref,
                    conn_id_opt,
                    endpoint,
                    "error",
                    latency_ms as i64,
                    0,
                    0,
                    0,
                    &upstream_body,
                    resp_json,
                )
                .await;
                persist_probe_status(connection_id, false, Some(&err)).await;
                return make_err(status, diag, err, latency_ms);
            }
            Err(err) => {
                record_probe_usage(
                    provider_alias,
                    &model_id,
                    &model_ref,
                    conn_id_opt,
                    endpoint,
                    "error",
                    latency_ms as i64,
                    0,
                    0,
                    0,
                    &upstream_body,
                    json!({ "error": err }),
                )
                .await;
                persist_probe_status(connection_id, false, Some(&err)).await;
                return make_err(0, "network_error", err, latency_ms);
            }
        }
    }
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

    #[test]
    fn openai_stream_tool_calls_translate_to_claude_blocks() {
        let ctx = StreamContext {
            upstream: UpstreamFormat::OpenAi,
            client: ClientFormat::Claude,
            model: "nvidia/test".to_string(),
            requested_model: "ATLAS".to_string(),
            is_combo: true,
            provider: "nvidia".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/messages".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (0, 0);

        let mut events = Vec::new();
        events.extend(transform_openai_payload(
            &ctx,
            &json!({ "choices": [{ "delta": { "role": "assistant", "content": "Checking..." } }] }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_openai_payload(
            &ctx,
            &json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_123",
                            "type": "function",
                            "function": { "name": "Bash", "arguments": "{\"command\":" }
                        }]
                    }
                }]
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_openai_payload(
            &ctx,
            &json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "function": { "arguments": "\"ls\"}" }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            }),
            &mut state,
            &mut p,
            &mut c,
        ));

        let joined = events.join("");
        assert!(joined.contains("event: message_start"), "{joined}");
        assert!(joined.contains("\"type\":\"text\""), "{joined}");
        assert!(joined.contains("Checking..."), "{joined}");
        assert!(joined.contains("\"type\":\"tool_use\""), "{joined}");
        assert!(joined.contains("\"id\":\"call_123\""), "{joined}");
        assert!(joined.contains("\"name\":\"Bash\""), "{joined}");
        assert!(joined.contains("\"index\":1"), "{joined}");
        assert!(joined.contains("\"type\":\"input_json_delta\""), "{joined}");
        assert!(joined.contains("{\\\"command\\\":"), "{joined}");
        assert!(joined.contains("\\\"ls\\\"}"), "{joined}");
        assert!(joined.contains("\"stop_reason\":\"tool_use\""), "{joined}");
        assert!(joined.contains("event: message_stop"), "{joined}");
    }

    #[test]
    fn openai_stream_remaps_opencode_tools_and_thinking_to_claude_blocks() {
        let catalog = claude_compat::ClientToolCatalog::from_claude_request(&json!({
            "tools": [
                {
                    "name": "Bash",
                    "input_schema": {
                        "type": "object",
                        "properties": { "command": { "type": "string" } },
                        "required": ["command"],
                        "additionalProperties": false
                    }
                },
                {
                    "name": "Read",
                    "input_schema": {
                        "type": "object",
                        "properties": { "file_path": { "type": "string" } },
                        "required": ["file_path"],
                        "additionalProperties": false
                    }
                }
            ]
        }));
        let ctx = StreamContext {
            upstream: UpstreamFormat::OpenAi,
            client: ClientFormat::Claude,
            model: "oc/test".to_string(),
            requested_model: "claude-opus-5".to_string(),
            is_combo: false,
            provider: "opencode".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/messages".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(catalog),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (0, 0);
        let mut events = Vec::new();
        events.extend(transform_openai_payload(
            &ctx,
            &json!({ "choices": [{ "delta": { "reasoning_content": "Let me inspect" } }] }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_openai_payload(
            &ctx,
            &json!({ "choices": [{ "delta": { "content": "Checking." } }] }),
            &mut state,
            &mut p,
            &mut c,
        ));
        // Interleaved parallel tool calls
        events.extend(transform_openai_payload(
            &ctx,
            &json!({ "choices": [{ "delta": { "tool_calls": [
                { "index": 0, "id": "call_0", "function": { "name": "shell", "arguments": "{\"command\":\"ls\"," } },
                { "index": 1, "id": "call_1", "function": { "name": "read", "arguments": "{\"path\":" } }
            ] } }] }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_openai_payload(
            &ctx,
            &json!({ "choices": [{ "delta": { "tool_calls": [
                { "index": 0, "function": { "arguments": "\"workdir\":\"/tmp\"}" } },
                { "index": 1, "function": { "arguments": "\"README.md\"}" } }
            ] }, "finish_reason": "tool_calls" }] }),
            &mut state,
            &mut p,
            &mut c,
        ));

        let joined = events.join("");
        assert!(joined.contains("\"type\":\"thinking\""), "{joined}");
        assert!(joined.contains("\"thinking\":\"Let me inspect\""), "{joined}");
        assert!(joined.contains("\"type\":\"text\""), "{joined}");
        assert!(joined.contains("\"name\":\"Bash\""), "{joined}");
        assert!(joined.contains("cd '/tmp' && ls"), "{joined}");
        assert!(joined.contains("\"name\":\"Read\""), "{joined}");
        assert!(joined.contains("\\\"file_path\\\":\\\"README.md\\\""), "{joined}");
        assert!(joined.contains("\"stop_reason\":\"tool_use\""), "{joined}");
    }

    #[test]
    fn claude_upstream_stream_remaps_tool_names_and_normalizes_args() {
        let catalog = claude_compat::ClientToolCatalog::from_claude_request(&json!({
            "tools": [
                {
                    "name": "Read",
                    "input_schema": {
                        "type": "object",
                        "properties": { "file_path": { "type": "string" } },
                        "required": ["file_path"],
                        "additionalProperties": false
                    }
                }
            ]
        }));
        let ctx = StreamContext {
            upstream: UpstreamFormat::Claude,
            client: ClientFormat::Claude,
            model: "oc/test".to_string(),
            requested_model: "claude-opus-5".to_string(),
            is_combo: false,
            provider: "opencode".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/messages".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(catalog),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (0, 0);
        let mut events = Vec::new();
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "tool_use", "id": "tu:1", "name": "read", "input": {} }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "input_json_delta", "partial_json": "{\"path\":\"Cargo.toml\"}" }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({ "type": "content_block_stop", "index": 0 }),
            &mut state,
            &mut p,
            &mut c,
        ));

        let joined = events.join("");
        assert!(joined.contains("\"name\":\"Read\""), "{joined}");
        assert!(joined.contains("\"id\":\"tu_1\""), "{joined}");
        assert!(joined.contains("\\\"file_path\\\":\\\"Cargo.toml\\\""), "{joined}");
    }

    #[test]
    fn claude_stream_tool_use_translates_to_openai_tool_calls() {
        let ctx = StreamContext {
            upstream: UpstreamFormat::Claude,
            client: ClientFormat::OpenAi,
            model: "opencode/union-alpha".to_string(),
            requested_model: "oc/union-alpha".to_string(),
            is_combo: false,
            provider: "opencode".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/chat/completions".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (0, 0);
        let mut events = Vec::new();
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_start",
                "index": 1,
                "content_block": { "type": "tool_use", "id": "toolu_1", "name": "skill_manage", "input": {} }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_delta",
                "index": 1,
                "delta": { "type": "input_json_delta", "partial_json": "{\"operations\":[{\"action\":\"patch\"}" }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_delta",
                "index": 1,
                "delta": { "type": "input_json_delta", "partial_json": "]}" }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" }, "usage": { "output_tokens": 12 } }),
            &mut state,
            &mut p,
            &mut c,
        ));

        let frames: Vec<Value> = events
            .iter()
            .filter_map(|e| e.strip_prefix("data: ").map(str::trim))
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .collect();
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[0]["choices"][0]["delta"]["tool_calls"][0]["index"], 0);
        assert_eq!(frames[0]["choices"][0]["delta"]["tool_calls"][0]["id"], "toolu_1");
        assert_eq!(
            frames[0]["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            "skill_manage"
        );
        let args = format!(
            "{}{}",
            frames[1]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap(),
            frames[2]["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap()
        );
        let parsed: Value = serde_json::from_str(&args).unwrap();
        assert_eq!(parsed["operations"][0]["action"], "patch");
        assert_eq!(frames[3]["choices"][0]["finish_reason"], "tool_calls");
    }

    #[test]
    fn openai_stream_normalizes_object_tool_arguments_and_omits_null_usage() {
        let ctx = StreamContext {
            upstream: UpstreamFormat::OpenAi,
            client: ClientFormat::OpenAi,
            model: "opencode/big-pickle".to_string(),
            requested_model: "oc/big-pickle".to_string(),
            is_combo: false,
            provider: "opencode".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/chat/completions".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (0, 0);
        let out = transform_openai_payload(
            &ctx,
            &json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": "skill_manage",
                                "arguments": { "operations": [{ "action": "patch", "name": "hermes-agent" }] }
                            }
                        }]
                    }
                }]
            }),
            &mut state,
            &mut p,
            &mut c,
        );
        let frame: Value = serde_json::from_str(out[0].strip_prefix("data: ").unwrap().trim()).unwrap();
        assert!(frame.get("usage").is_none());
        let args_str = frame["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .expect("arguments must be serialized to string");
        let parsed: Value = serde_json::from_str(args_str).unwrap();
        assert_eq!(parsed["operations"][0]["action"], "patch");
    }

    #[test]
    fn openai_stream_tool_calls_translate_to_responses_events() {
        let ctx = StreamContext {
            upstream: UpstreamFormat::OpenAi,
            client: ClientFormat::Responses,
            model: "opencode/big-pickle".to_string(),
            requested_model: "oc/big-pickle".to_string(),
            is_combo: false,
            provider: "opencode".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/responses".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (10, 5);
        let mut events = Vec::new();
        events.extend(transform_openai_payload(
            &ctx,
            &json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "call_r1",
                            "type": "function",
                            "function": { "name": "skill_manage", "arguments": "{\"operations\":" }
                        }]
                    }
                }]
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_openai_payload(
            &ctx,
            &json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "function": { "arguments": "[{\"action\":\"patch\"}]}" }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        let frames: Vec<Value> = events
            .iter()
            .filter_map(|e| e.strip_prefix("data: ").map(str::trim))
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .collect();
        assert!(frames.iter().any(|f| f["type"] == "response.output_item.added"
            && f["item"]["type"] == "function_call"
            && f["item"]["name"] == "skill_manage"));
        assert!(
            frames
                .iter()
                .any(|f| f["type"] == "response.function_call_arguments.delta")
        );
        let done = frames
            .iter()
            .find(|f| f["type"] == "response.output_item.done" && f["item"]["type"] == "function_call")
            .expect("expected function_call output_item.done");
        let parsed: Value = serde_json::from_str(done["item"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["operations"][0]["action"], "patch");
        assert!(frames.iter().any(|f| f["type"] == "response.completed"));
    }

    #[test]
    fn claude_stream_tool_use_translates_to_responses_events() {
        let ctx = StreamContext {
            upstream: UpstreamFormat::Claude,
            client: ClientFormat::Responses,
            model: "opencode/union-alpha".to_string(),
            requested_model: "oc/union-alpha".to_string(),
            is_combo: false,
            provider: "opencode".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/responses".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut state = SseState::new();
        let (mut p, mut c) = (0, 0);
        let mut events = Vec::new();
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "tool_use", "id": "toolu_r1", "name": "skill_manage", "input": {} }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "input_json_delta", "partial_json": "{\"action\":\"patch\"}" }
            }),
            &mut state,
            &mut p,
            &mut c,
        ));
        events.extend(transform_claude_payload(
            &ctx,
            &json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" }, "usage": { "output_tokens": 7 } }),
            &mut state,
            &mut p,
            &mut c,
        ));
        let frames: Vec<Value> = events
            .iter()
            .filter_map(|e| e.strip_prefix("data: ").map(str::trim))
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .collect();
        let done = frames
            .iter()
            .find(|f| f["type"] == "response.output_item.done")
            .expect("expected output_item.done");
        assert_eq!(done["item"]["call_id"], "toolu_r1");
        assert_eq!(done["item"]["arguments"], "{\"action\":\"patch\"}");
        assert!(frames.iter().any(|f| f["type"] == "response.completed"));
    }

    #[test]
    fn gemini_stream_function_call_translates_to_openai_and_claude() {
        let gem_chunk = json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [{
                        "functionCall": { "name": "skill_manage", "args": { "action": "patch" } }
                    }]
                },
                "finishReason": "STOP"
            }],
            "usageMetadata": { "promptTokenCount": 4, "candidatesTokenCount": 3 }
        });

        let openai_ctx = StreamContext {
            upstream: UpstreamFormat::Gemini,
            client: ClientFormat::OpenAi,
            model: "opencode-go/gemini-2.5-pro".to_string(),
            requested_model: "ocg/gemini-2.5-pro".to_string(),
            is_combo: false,
            provider: "opencode-go".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/chat/completions".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut st = SseState::new();
        let (mut p, mut c) = (0, 0);
        let out = transform_gemini_payload(&openai_ctx, &gem_chunk, &mut st, &mut p, &mut c);
        let frame: Value = serde_json::from_str(out[0].strip_prefix("data: ").unwrap().trim()).unwrap();
        assert_eq!(
            frame["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            "skill_manage"
        );
        assert_eq!(frame["choices"][0]["finish_reason"], "tool_calls");

        let claude_ctx = StreamContext {
            upstream: UpstreamFormat::Gemini,
            client: ClientFormat::Claude,
            model: "opencode-go/gemini-2.5-pro".to_string(),
            requested_model: "ocg/gemini-2.5-pro".to_string(),
            is_combo: false,
            provider: "opencode-go".to_string(),
            connection_id: None,
            api_key_id: None,
            endpoint: "/v1/messages".to_string(),
            started: std::time::Instant::now(),
            renamed_tools: HashMap::new(),
            client_tools: Arc::new(claude_compat::ClientToolCatalog::default()),
            reasoning_alias_fields: false,
            transparent_passthrough: false,
        };
        let mut st2 = SseState::new();
        let (mut p2, mut c2) = (0, 0);
        let joined = transform_gemini_payload(&claude_ctx, &gem_chunk, &mut st2, &mut p2, &mut c2).join("");
        assert!(joined.contains("\"type\":\"tool_use\""), "{joined}");
        assert!(joined.contains("\"name\":\"skill_manage\""), "{joined}");
        assert!(joined.contains("\"stop_reason\":\"tool_use\""), "{joined}");
    }
}
