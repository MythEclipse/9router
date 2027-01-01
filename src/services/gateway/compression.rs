use std::collections::HashSet;

use axum::response::IntoResponse;
use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::chat::{self, ClientFormat};
use crate::services::storage::{kv, now_iso, settings};

const CHECKPOINT_SCOPE: &str = "checkpoints";
const DEFAULT_KEEP_RECENT: usize = 12;
const MIN_KEEP_RECENT: usize = 2;
const DEFAULT_MAX_TOOL_CHARS: usize = 4_000;
const MIN_MAX_TOOL_CHARS: usize = 200;
const MAX_SUMMARIZER_TRANSCRIPT_CHARS: usize = 48_000;
const MAX_SUMMARIZER_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const COMPACTION_SYSTEM_PROMPT: &str = "You are a context compaction assistant. Produce a concise, factual summary of the earlier conversation below so work can continue seamlessly. Preserve: user goals, decisions made, key file paths/identifiers/commands, tool outcomes, errors encountered, and open questions. Do not invent facts.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum PayloadKind {
    Messages,
    Input,
    Contents,
}

impl PayloadKind {
    fn key(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Input => "input",
            Self::Contents => "contents",
        }
    }

    fn detect(body: &Value) -> Option<Self> {
        if body.get("messages").is_some_and(Value::is_array) {
            Some(Self::Messages)
        } else if body.get("input").is_some_and(Value::is_array) {
            Some(Self::Input)
        } else if body.get("contents").is_some_and(Value::is_array) {
            Some(Self::Contents)
        } else {
            None
        }
    }
}

pub fn estimate_value_tokens(val: &Value) -> usize {
    match val {
        Value::Null => 0,
        Value::String(s) if s.is_empty() => 0,
        Value::Array(a) if a.is_empty() => 0,
        Value::Object(o) if o.is_empty() => 0,
        other => {
            let len = serde_json::to_string(other).map(|s| s.len()).unwrap_or(0);
            (len / 4).max(1)
        }
    }
}

pub fn estimate_payload_tokens(body: &Value) -> usize {
    let mut total = 0usize;
    for key in ["system", "messages", "input", "contents", "snapshot", "state"] {
        if let Some(val) = body.get(key) {
            total += estimate_value_tokens(val);
        }
    }
    total
}

fn count_payload_messages(body: &Value) -> usize {
    for key in ["messages", "input", "contents"] {
        if let Some(arr) = body.get(key).and_then(Value::as_array) {
            return arr.len();
        }
    }
    0
}

pub fn checkpoint_meta(record: &Value) -> Value {
    json!({
        "id": record.get("id").cloned().unwrap_or(Value::Null),
        "object": "checkpoint",
        "api_version": "v2",
        "status": record.get("status").cloned().unwrap_or_else(|| json!("ready")),
        "session_id": record.get("session_id").cloned().unwrap_or(Value::Null),
        "model": record.get("model").cloned().unwrap_or(Value::Null),
        "reason": record.get("reason").cloned().unwrap_or_else(|| json!("pre_compress")),
        "estimated_tokens": record.get("estimated_tokens").cloned().unwrap_or_else(|| json!(0)),
        "message_count": record.get("message_count").cloned().unwrap_or_else(|| json!(0)),
        "created_at": record.get("created_at").cloned().unwrap_or(Value::Null),
        "createdAt": record.get("createdAt").cloned().unwrap_or(Value::Null),
        "metadata": record.get("metadata").cloned().unwrap_or(Value::Null),
    })
}

pub async fn create_checkpoint(body: &Value) -> Result<Value, (u16, String)> {
    let has_payload = ["messages", "input", "contents", "snapshot", "state"]
        .iter()
        .any(|k| body.get(*k).is_some_and(|v| !v.is_null()));
    if !has_payload {
        return Err((
            400,
            "Checkpoint requires at least one of: messages, input, contents, snapshot".to_string(),
        ));
    }

    let id = format!("chk_{}", uuid::Uuid::new_v4().simple());
    let created_at = chrono::Utc::now().timestamp();
    let created_iso = now_iso();
    let session_id = body
        .get("session_id")
        .or_else(|| body.get("sessionId"))
        .or_else(|| body.get("conversation_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let reason = body
        .get("reason")
        .or_else(|| body.get("phase"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("pre_compress")
        .to_string();
    let estimated_tokens = body
        .get("estimated_tokens")
        .or_else(|| body.get("token_count"))
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or_else(|| estimate_payload_tokens(body));
    let message_count = count_payload_messages(body);
    let metadata = body.get("metadata").cloned().unwrap_or(Value::Null);

    let mut record = json!({
        "id": id,
        "object": "checkpoint",
        "api_version": "v2",
        "status": "ready",
        "session_id": session_id,
        "model": model,
        "reason": reason,
        "estimated_tokens": estimated_tokens,
        "message_count": message_count,
        "created_at": created_at,
        "createdAt": created_iso,
        "metadata": metadata,
    });
    if let Some(map) = record.as_object_mut() {
        for key in ["system", "messages", "input", "contents", "snapshot", "state"] {
            if let Some(val) = body.get(key)
                && !val.is_null()
            {
                map.insert(key.into(), val.clone());
            }
        }
    }

    kv::put(CHECKPOINT_SCOPE, &id, &record)
        .await
        .map_err(|e| (500, format!("Failed to persist checkpoint: {e}")))?;
    Ok(record)
}

pub async fn list_checkpoints_filtered(session_id: Option<&str>) -> laravel::Result<Vec<Value>> {
    let filter = session_id.map(str::trim).filter(|s| !s.is_empty());
    let mut records = kv::list(CHECKPOINT_SCOPE).await?;
    if let Some(sid) = filter {
        records.retain(|r| r.get("session_id").and_then(Value::as_str) == Some(sid));
    }
    records.sort_by(|a, b| {
        let ta = a.get("created_at").and_then(Value::as_i64).unwrap_or(0);
        let tb = b.get("created_at").and_then(Value::as_i64).unwrap_or(0);
        tb.cmp(&ta).then_with(|| {
            let ia = a.get("id").and_then(Value::as_str).unwrap_or("");
            let ib = b.get("id").and_then(Value::as_str).unwrap_or("");
            ib.cmp(ia)
        })
    });
    Ok(records.iter().map(checkpoint_meta).collect())
}

pub async fn get_checkpoint(id: &str) -> laravel::Result<Option<Value>> {
    kv::get(CHECKPOINT_SCOPE, id).await
}

pub async fn delete_checkpoint(id: &str) -> laravel::Result<bool> {
    if kv::get(CHECKPOINT_SCOPE, id).await?.is_none() {
        return Ok(false);
    }
    kv::delete(CHECKPOINT_SCOPE, id).await?;
    Ok(true)
}

pub async fn store_checkpoint(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    match create_checkpoint(&body).await {
        Ok(record) => Ok(Response::new(Json(checkpoint_meta(&record)))),
        Err((status, msg)) => Ok(error_json_with_code(status, &msg, "invalid_request_error")),
    }
}

pub async fn list_checkpoints(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let session_id = request.uri().query().and_then(|q| {
        q.split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(k, _)| *k == "session_id")
            .map(|(_, v)| v.to_string())
    });
    let data = list_checkpoints_filtered(session_id.as_deref()).await?;
    Ok(Response::new(Json(json!({ "object": "list", "data": data }))))
}

pub async fn show_checkpoint(id: String, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    match get_checkpoint(&id).await? {
        Some(record) => Ok(Response::new(Json(record))),
        None => Ok(error_json_with_code(404, "Checkpoint not found", "not_found")),
    }
}

pub async fn destroy_checkpoint(id: String, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    if !delete_checkpoint(&id).await? {
        return Ok(error_json_with_code(404, "Checkpoint not found", "not_found"));
    }
    Ok(Response::new(Json(
        json!({ "id": id, "object": "checkpoint", "deleted": true }),
    )))
}

fn error_json_with_code(status: u16, message: &str, code: &str) -> Response {
    let err_type = if status >= 500 {
        "server_error"
    } else {
        "invalid_request_error"
    };
    Response::new(Json(json!({
        "error": {
            "message": message,
            "type": err_type,
            "code": code,
        }
    })))
    .with_status(status)
}

fn is_system_message(msg: &Value) -> bool {
    matches!(msg.get("role").and_then(Value::as_str), Some("system" | "developer"))
}

fn is_tool_reply_message(msg: &Value) -> bool {
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
    if role == "tool" || role == "function" {
        return true;
    }
    if role == "user"
        && let Some(blocks) = msg.get("content").and_then(Value::as_array)
    {
        return blocks
            .iter()
            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"));
    }
    false
}

fn is_gemini_tool_response(item: &Value) -> bool {
    item.get("parts")
        .and_then(Value::as_array)
        .is_some_and(|parts| parts.iter().any(|p| p.get("functionResponse").is_some_and(|v| !v.is_null())))
}

fn split_messages_safely(items: &[Value], keep_recent: usize) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let mut system = Vec::new();
    let mut non_system = Vec::new();
    for item in items {
        if is_system_message(item) {
            system.push(item.clone());
        } else {
            non_system.push(item.clone());
        }
    }
    let mut split = non_system.len().saturating_sub(keep_recent);
    while split > 0 && is_tool_reply_message(&non_system[split]) {
        split -= 1;
    }
    let recent = non_system.split_off(split);
    (system, non_system, recent)
}

fn split_responses_input_safely(items: &[Value], keep_recent: usize) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let mut system = Vec::new();
    let mut non_system = Vec::new();
    for item in items {
        if is_system_message(item) {
            system.push(item.clone());
        } else {
            non_system.push(item.clone());
        }
    }
    let mut split = non_system.len().saturating_sub(keep_recent);
    let mut required_call_ids: HashSet<String> = HashSet::new();
    for item in &non_system[split..] {
        if item.get("type").and_then(Value::as_str) == Some("function_call_output")
            && let Some(cid) = item.get("call_id").and_then(Value::as_str)
        {
            required_call_ids.insert(cid.to_string());
        }
    }
    while split > 0 {
        let cur_is_output = non_system[split].get("type").and_then(Value::as_str) == Some("function_call_output");
        let prev_is_required_call = non_system[split - 1].get("type").and_then(Value::as_str) == Some("function_call")
            && non_system[split - 1]
                .get("call_id")
                .and_then(Value::as_str)
                .is_some_and(|cid| required_call_ids.contains(cid));
        if cur_is_output || prev_is_required_call {
            split -= 1;
            if non_system[split].get("type").and_then(Value::as_str) == Some("function_call_output")
                && let Some(cid) = non_system[split].get("call_id").and_then(Value::as_str)
            {
                required_call_ids.insert(cid.to_string());
            }
        } else {
            break;
        }
    }
    let recent = non_system.split_off(split);
    (system, non_system, recent)
}

fn split_gemini_contents_safely(items: &[Value], keep_recent: usize) -> (Vec<Value>, Vec<Value>) {
    let mut non_system = items.to_vec();
    let mut split = non_system.len().saturating_sub(keep_recent);
    while split > 0 && is_gemini_tool_response(&non_system[split]) {
        split -= 1;
    }
    let recent = non_system.split_off(split);
    (non_system, recent)
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let half = max_chars / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(count.saturating_sub(half)).collect();
    let omitted = count.saturating_sub(head.chars().count() + tail.chars().count());
    format!("{head}\n...[truncated {omitted} chars]...\n{tail}")
}

fn trim_recent_items(items: &mut [Value], kind: PayloadKind, max_tool_chars: usize) {
    match kind {
        PayloadKind::Messages => {
            let mut wrapper = json!({ "messages": items });
            chat::compress_tool_outputs(&mut wrapper, max_tool_chars);
            if let Some(updated) = wrapper.get("messages").and_then(Value::as_array) {
                for (dst, src) in items.iter_mut().zip(updated.iter()) {
                    *dst = src.clone();
                }
            }
        }
        PayloadKind::Input => {
            for item in items.iter_mut() {
                if item.get("type").and_then(Value::as_str) == Some("function_call_output")
                    && let Some(Value::String(output)) = item.get_mut("output")
                {
                    *output = truncate_text(output, max_tool_chars);
                }
            }
        }
        PayloadKind::Contents => {
            for item in items.iter_mut() {
                if let Some(parts) = item.get_mut("parts").and_then(Value::as_array_mut) {
                    for part in parts {
                        if let Some(resp) = part.get_mut("functionResponse").and_then(|v| v.get_mut("response"))
                            && let Some(obj) = resp.as_object_mut()
                        {
                            for val in obj.values_mut() {
                                if let Value::String(s) = val {
                                    *s = truncate_text(s, max_tool_chars);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn extract_item_text(item: &Value, kind: PayloadKind) -> String {
    match kind {
        PayloadKind::Messages => {
            let role = item.get("role").and_then(Value::as_str).unwrap_or("unknown");
            let mut parts = Vec::new();
            match item.get("content") {
                Some(Value::String(s)) if !s.trim().is_empty() => parts.push(s.trim().to_string()),
                Some(Value::Array(blocks)) => {
                    for b in blocks {
                        let btype = b.get("type").and_then(Value::as_str).unwrap_or("");
                        if btype == "tool_use" {
                            let name = b.get("name").and_then(Value::as_str).unwrap_or("tool");
                            parts.push(format!("[tool_use: {name}]"));
                        } else if btype == "tool_result" {
                            let preview = match b.get("content") {
                                Some(Value::String(s)) => truncate_text(s, 300),
                                Some(v) => truncate_text(&v.to_string(), 300),
                                None => String::new(),
                            };
                            parts.push(format!("[tool_result: {preview}]"));
                        } else if let Some(t) = b.get("text").and_then(Value::as_str)
                            && !t.trim().is_empty()
                        {
                            parts.push(t.trim().to_string());
                        }
                    }
                }
                _ => {}
            }
            if let Some(calls) = item.get("tool_calls").and_then(Value::as_array) {
                for tc in calls {
                    let name = tc
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    parts.push(format!("[tool_call: {name}]"));
                }
            }
            format!("[{role}]: {}", parts.join(" "))
        }
        PayloadKind::Input => {
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type == "function_call" {
                let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                return format!("[tool_call: {name}]");
            }
            if item_type == "function_call_output" {
                let out = item.get("output").and_then(Value::as_str).unwrap_or("");
                return format!("[tool_result: {}]", truncate_text(out, 300));
            }
            let role = item.get("role").and_then(Value::as_str).unwrap_or("unknown");
            let text = match item.get("content") {
                Some(Value::String(s)) => s.trim().to_string(),
                Some(Value::Array(blocks)) => blocks
                    .iter()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            };
            format!("[{role}]: {text}")
        }
        PayloadKind::Contents => {
            let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
            let mut parts = Vec::new();
            if let Some(arr) = item.get("parts").and_then(Value::as_array) {
                for p in arr {
                    if let Some(t) = p.get("text").and_then(Value::as_str)
                        && !t.trim().is_empty()
                    {
                        parts.push(t.trim().to_string());
                    } else if let Some(fc) = p.get("functionCall") {
                        let name = fc.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[tool_call: {name}]"));
                    } else if let Some(fr) = p.get("functionResponse") {
                        let name = fr.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[tool_result: {name}]"));
                    }
                }
            }
            format!("[{role}]: {}", parts.join(" "))
        }
    }
}

fn render_transcript(older: &[Value], kind: PayloadKind, max_item_chars: usize) -> String {
    let mut lines = Vec::with_capacity(older.len());
    for item in older {
        let line = extract_item_text(item, kind);
        lines.push(truncate_text(&line, max_item_chars));
    }
    truncate_text(&lines.join("\n"), MAX_SUMMARIZER_TRANSCRIPT_CHARS)
}

fn build_deterministic_digest(older: &[Value], kind: PayloadKind) -> String {
    let mut user_notes: Vec<String> = Vec::new();
    let mut assistant_notes: Vec<String> = Vec::new();
    let mut tools_used: Vec<String> = Vec::new();
    let mut seen_tools: HashSet<String> = HashSet::new();

    let push_tool = |name: &str, seen: &mut HashSet<String>, list: &mut Vec<String>| {
        if !name.is_empty() && seen.insert(name.to_string()) {
            list.push(name.to_string());
        }
    };

    for item in older {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        if let Some(calls) = item.get("tool_calls").and_then(Value::as_array) {
            for tc in calls {
                if let Some(name) = tc.pointer("/function/name").and_then(Value::as_str) {
                    push_tool(name, &mut seen_tools, &mut tools_used);
                }
            }
        }
        if item.get("type").and_then(Value::as_str) == Some("function_call")
            && let Some(name) = item.get("name").and_then(Value::as_str)
        {
            push_tool(name, &mut seen_tools, &mut tools_used);
        }
        if let Some(parts) = item.get("parts").and_then(Value::as_array) {
            for p in parts {
                if let Some(name) = p.pointer("/functionCall/name").and_then(Value::as_str) {
                    push_tool(name, &mut seen_tools, &mut tools_used);
                }
            }
        }
        if let Some(blocks) = item.get("content").and_then(Value::as_array) {
            for b in blocks {
                if b.get("type").and_then(Value::as_str) == Some("tool_use")
                    && let Some(name) = b.get("name").and_then(Value::as_str)
                {
                    push_tool(name, &mut seen_tools, &mut tools_used);
                }
            }
        }
        let text = extract_item_text(item, kind);
        let snippet = truncate_text(text.trim(), 220);
        if role == "user" && !snippet.is_empty() && user_notes.len() < 8 {
            user_notes.push(format!("- {snippet}"));
        } else if (role == "assistant" || role == "model") && !snippet.is_empty() && assistant_notes.len() < 6 {
            assistant_notes.push(format!("- {snippet}"));
        }
    }

    let mut sections = vec![format!("Compacted {} earlier messages deterministically.", older.len())];
    if !user_notes.is_empty() {
        sections.push(format!("Earlier user requests:\n{}", user_notes.join("\n")));
    }
    if !tools_used.is_empty() {
        sections.push(format!("Tools used: {}", tools_used.join(", ")));
    }
    if !assistant_notes.is_empty() {
        sections.push(format!("Earlier assistant notes:\n{}", assistant_notes.join("\n")));
    }
    sections.join("\n\n")
}

async fn summarize_with_model(request: Request, model: &str, transcript: &str) -> Result<String, String> {
    let summary_req = json!({
        "model": model,
        "stream": false,
        "temperature": 0.2,
        "max_tokens": 2048,
        "messages": [
            { "role": "system", "content": COMPACTION_SYSTEM_PROMPT },
            { "role": "user", "content": transcript },
        ],
    });
    let resp = chat::handle_value(request, ClientFormat::OpenAi, summary_req)
        .await
        .map_err(|e| format!("Summarizer request failed: {e}"))?;
    let axum_resp = resp.into_response();
    let status = axum_resp.status();
    let bytes = axum::body::to_bytes(axum_resp.into_body(), MAX_SUMMARIZER_RESPONSE_BYTES)
        .await
        .map_err(|e| format!("Failed to read summarizer response: {e}"))?;
    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|_| format!("Summarizer returned invalid JSON (HTTP {})", status.as_u16()))?;
    if !status.is_success() {
        let msg = parsed
            .pointer("/error/message")
            .or_else(|| parsed.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Summarizer upstream error");
        return Err(format!("HTTP {}: {msg}", status.as_u16()));
    }
    let content = parsed
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Summarizer returned empty content".to_string())?;
    Ok(content.to_string())
}

fn summary_item(kind: PayloadKind, text: String) -> Value {
    match kind {
        PayloadKind::Messages => json!({ "role": "user", "content": text }),
        PayloadKind::Input => json!({ "role": "user", "content": text }),
        PayloadKind::Contents => json!({ "role": "user", "parts": [{ "text": text }] }),
    }
}

pub async fn compress_context(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(kind) = PayloadKind::detect(&body) else {
        return Ok(error_json_with_code(
            400,
            "Compression requires an array field: messages, input, or contents",
            "invalid_request_error",
        ));
    };

    let strategy = body
        .get("strategy")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "hybrid".to_string());
    if !matches!(strategy.as_str(), "hybrid" | "llm" | "prune") {
        return Ok(error_json_with_code(
            400,
            "Invalid strategy. Expected one of: hybrid, llm, prune",
            "invalid_request_error",
        ));
    }

    let app_settings = settings::read().await.ok();
    let keep_recent = body
        .get("keep_recent")
        .or_else(|| body.get("keep_recent_messages"))
        .or_else(|| body.get("max_messages"))
        .and_then(Value::as_u64)
        .or_else(|| {
            app_settings
                .as_ref()
                .and_then(|s| s.get("maxMessagesLimit"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(DEFAULT_KEEP_RECENT as u64)
        .max(MIN_KEEP_RECENT as u64) as usize;

    let max_tool_chars = body
        .get("max_tool_chars")
        .and_then(Value::as_u64)
        .or_else(|| {
            app_settings
                .as_ref()
                .and_then(|s| s.get("rtkMaxChars"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(DEFAULT_MAX_TOOL_CHARS as u64)
        .max(MIN_MAX_TOOL_CHARS as u64) as usize;

    let target_tokens = body
        .get("target_tokens")
        .or_else(|| body.get("max_tokens"))
        .or_else(|| body.get("context_limit"))
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let force = body.get("force").and_then(Value::as_bool).unwrap_or(false);

    let summarizer_model = body
        .get("summarizer_model")
        .or_else(|| body.get("compression_model"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            app_settings
                .as_ref()
                .and_then(|s| s.get("compressionModel"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            body.get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let save_checkpoint = body.get("checkpoint").and_then(Value::as_bool).unwrap_or(true);
    let require_checkpoint = body.get("require_checkpoint").and_then(Value::as_bool).unwrap_or(false);
    let existing_checkpoint_id = body
        .get("checkpoint_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let original_tokens = estimate_payload_tokens(&body);
    let original_items = body.get(kind.key()).and_then(Value::as_array).cloned().unwrap_or_default();
    let original_messages = original_items.len();

    if !force && target_tokens.is_some_and(|limit| original_tokens <= limit) {
        let mut resp = json!({
            "object": "context.compression",
            "compressed": false,
            "strategy": "noop",
            "checkpoint_id": Value::Null,
            "checkpoint": Value::Null,
            "model": summarizer_model,
            "summary": Value::Null,
            "fallback_reason": Value::Null,
            "stats": {
                "original_tokens": original_tokens,
                "compressed_tokens": original_tokens,
                "saved_tokens": 0,
                "compression_ratio": 1.0,
                "original_messages": original_messages,
                "compressed_messages": original_messages,
                "compacted_messages": 0,
            },
        });
        if let Some(map) = resp.as_object_mut() {
            map.insert(kind.key().into(), Value::Array(original_items));
            if let Some(sys) = body.get("system") {
                map.insert("system".into(), sys.clone());
            }
        }
        return Ok(Response::new(Json(resp)));
    }

    let checkpoint_record = if let Some(ref cid) = existing_checkpoint_id {
        get_checkpoint(cid).await.ok().flatten()
    } else if save_checkpoint {
        match create_checkpoint(&body).await {
            Ok(rec) => Some(rec),
            Err((_, msg)) if require_checkpoint => {
                return Ok(error_json_with_code(
                    500,
                    &format!("BLOCKED_MISSING_PREREQUISITE: required pre-compress checkpoint unavailable: {msg}"),
                    "BLOCKED_MISSING_PREREQUISITE",
                ));
            }
            Err(_) => None,
        }
    } else {
        None
    };

    let checkpoint_id = checkpoint_record
        .as_ref()
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(existing_checkpoint_id);
    let checkpoint_summary = checkpoint_record.as_ref().map(checkpoint_meta);

    let (system_items, older, mut recent) = match kind {
        PayloadKind::Messages => split_messages_safely(&original_items, keep_recent),
        PayloadKind::Input => split_responses_input_safely(&original_items, keep_recent),
        PayloadKind::Contents => {
            let (old, rec) = split_gemini_contents_safely(&original_items, keep_recent);
            (Vec::new(), old, rec)
        }
    };

    let recent_before = recent.clone();
    trim_recent_items(&mut recent, kind, max_tool_chars);
    let recent_trimmed = recent != recent_before;

    if older.is_empty() && !recent_trimmed {
        let mut resp = json!({
            "object": "context.compression",
            "compressed": false,
            "strategy": "noop",
            "checkpoint_id": checkpoint_id,
            "checkpoint": checkpoint_summary,
            "model": summarizer_model,
            "summary": Value::Null,
            "fallback_reason": Value::Null,
            "stats": {
                "original_tokens": original_tokens,
                "compressed_tokens": original_tokens,
                "saved_tokens": 0,
                "compression_ratio": 1.0,
                "original_messages": original_messages,
                "compressed_messages": original_messages,
                "compacted_messages": 0,
            },
        });
        if let Some(map) = resp.as_object_mut() {
            map.insert(kind.key().into(), Value::Array(original_items));
            if let Some(sys) = body.get("system") {
                map.insert("system".into(), sys.clone());
            }
        }
        return Ok(Response::new(Json(resp)));
    }

    let compacted_count = older.len();
    let mut strategy_used = "tool_trim";
    let mut summary_text: Option<String> = None;
    let mut fallback_reason: Option<String> = None;
    let mut out_items = system_items;

    if !older.is_empty() {
        if strategy == "llm" && summarizer_model.is_none() {
            return Ok(Response::new(Json(json!({
                "error": {
                    "message": "strategy 'llm' requires summarizer_model or model",
                    "type": "invalid_request_error",
                    "code": "missing_model",
                    "checkpoint_id": checkpoint_id,
                }
            })))
            .with_status(400));
        }

        let summary = if strategy != "prune"
            && let Some(ref model) = summarizer_model
        {
            let transcript = render_transcript(&older, kind, max_tool_chars);
            match summarize_with_model(request, model, &transcript).await {
                Ok(text) => {
                    strategy_used = "llm_summary";
                    text
                }
                Err(reason) => {
                    if strategy == "llm" {
                        return Ok(Response::new(Json(json!({
                            "error": {
                                "message": reason,
                                "type": "server_error",
                                "code": "compression_failed",
                                "checkpoint_id": checkpoint_id,
                            }
                        })))
                        .with_status(502));
                    }
                    strategy_used = "deterministic_fallback";
                    fallback_reason = Some(reason);
                    build_deterministic_digest(&older, kind)
                }
            }
        } else {
            strategy_used = "deterministic_prune";
            build_deterministic_digest(&older, kind)
        };

        let chk_suffix = checkpoint_id
            .as_deref()
            .map(|id| format!(", checkpoint={id}"))
            .unwrap_or_default();
        let framed = format!("[Compacted earlier conversation ({compacted_count} messages{chk_suffix})]\n\n{summary}");
        summary_text = Some(summary);
        out_items.push(summary_item(kind, framed));
    }

    out_items.extend(recent);
    let compressed_messages = out_items.len();

    let mut compressed_probe = json!({});
    if let Some(map) = compressed_probe.as_object_mut() {
        map.insert(kind.key().into(), Value::Array(out_items.clone()));
        if let Some(sys) = body.get("system") {
            map.insert("system".into(), sys.clone());
        }
    }
    let compressed_tokens = estimate_payload_tokens(&compressed_probe);
    let saved_tokens = original_tokens.saturating_sub(compressed_tokens);
    let compression_ratio = if original_tokens > 0 {
        ((compressed_tokens as f64 / original_tokens as f64) * 1000.0).round() / 1000.0
    } else {
        1.0
    };

    crate::services::console_log::push(format!(
        "[INFO] [COMPRESS] strategy={strategy_used} · {original_messages}→{compressed_messages} msgs · {original_tokens}→{compressed_tokens} tok (saved {saved_tokens}){}",
        checkpoint_id
            .as_deref()
            .map(|id| format!(" · chk={id}"))
            .unwrap_or_default()
    ));

    let mut resp = json!({
        "object": "context.compression",
        "compressed": true,
        "strategy": strategy_used,
        "checkpoint_id": checkpoint_id,
        "checkpoint": checkpoint_summary,
        "model": summarizer_model,
        "summary": summary_text,
        "fallback_reason": fallback_reason,
        "stats": {
            "original_tokens": original_tokens,
            "compressed_tokens": compressed_tokens,
            "saved_tokens": saved_tokens,
            "compression_ratio": compression_ratio,
            "original_messages": original_messages,
            "compressed_messages": compressed_messages,
            "compacted_messages": compacted_count,
        },
    });
    if let Some(map) = resp.as_object_mut() {
        map.insert(kind.key().into(), Value::Array(out_items));
        if let Some(sys) = body.get("system") {
            map.insert("system".into(), sys.clone());
        }
    }
    Ok(Response::new(Json(resp)))
}
