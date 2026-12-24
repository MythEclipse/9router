//! Kiro / AWS CodeWhisperer protocol converter:
//! - IEEE CRC32 & AWS EventStream binary frame codec (encode + streaming decode)
//! - Kiro IDE identity headers & auth-aware endpoint ordering
//! - OpenAI chat completions -> Kiro `conversationState` request translator
//! - Kiro EventStream -> OpenAI chat completion chunk & non-stream JSON converter

use std::collections::BTreeMap;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

const EVENTSTREAM_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const EVENTSTREAM_MAX_HEADERS_BYTES: usize = 128 * 1024;
const KIRO_CODEWHISPERER_TARGET: &str = "AmazonCodeWhispererStreamingService.GenerateAssistantResponse";
const KIRO_DEFAULT_BUILDER_ID_PROFILE_ARN: &str = "arn:aws:codewhisperer:us-east-1:638616132270:profile/AAAACCCCXXXX";
const KIRO_DEFAULT_SOCIAL_PROFILE_ARN: &str = "arn:aws:codewhisperer:us-east-1:699475941385:profile/EHGA3GRVQMUK";
const KIRO_TOOL_NAME_MAX_LENGTH: usize = 64;
const KIRO_TOOL_DESCRIPTION_MAX_LENGTH: usize = 10237;
const KIRO_THINKING_BUDGET_DEFAULT: u32 = 16000;

/// Compute standard IEEE 802.3 CRC32 (polynomial 0xEDB88320).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[derive(Debug, Clone)]
pub struct EventStreamFrame {
    pub headers: BTreeMap<String, String>,
    pub payload: Option<Value>,
}

/// Parse one complete AWS EventStream binary frame.
pub fn parse_event_frame(data: &[u8]) -> Result<EventStreamFrame, String> {
    if data.len() < 16 {
        return Err("AWS EventStream frame is shorter than 16 bytes".to_string());
    }
    let total_length = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let headers_length = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let prelude_crc = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    if total_length != data.len() {
        return Err("AWS EventStream frame length does not match its prelude".to_string());
    }
    if total_length > EVENTSTREAM_MAX_MESSAGE_BYTES
        || headers_length > EVENTSTREAM_MAX_HEADERS_BYTES
        || headers_length > total_length - 16
    {
        return Err("AWS EventStream frame bounds are invalid".to_string());
    }
    if prelude_crc != crc32(&data[0..8]) {
        return Err("AWS EventStream prelude CRC mismatch".to_string());
    }
    let msg_crc = u32::from_be_bytes([
        data[total_length - 4],
        data[total_length - 3],
        data[total_length - 2],
        data[total_length - 1],
    ]);
    if msg_crc != crc32(&data[0..total_length - 4]) {
        return Err("AWS EventStream message CRC mismatch".to_string());
    }

    let mut headers = BTreeMap::new();
    let mut offset = 12usize;
    let header_end = offset + headers_length;
    while offset < header_end {
        let name_len = data[offset] as usize;
        offset += 1;
        if offset + name_len + 1 > header_end {
            return Err("AWS EventStream header name exceeds bounds".to_string());
        }
        let name = std::str::from_utf8(&data[offset..offset + name_len])
            .map_err(|_| "AWS EventStream header name is not UTF-8".to_string())?
            .to_string();
        offset += name_len;
        let header_type = data[offset];
        offset += 1;
        match header_type {
            0 => {
                headers.insert(name, "true".to_string());
            }
            1 => {
                headers.insert(name, "false".to_string());
            }
            2 => {
                if offset + 1 > header_end {
                    return Err("AWS EventStream i8 header truncated".to_string());
                }
                headers.insert(name, (data[offset] as i8).to_string());
                offset += 1;
            }
            3 => {
                if offset + 2 > header_end {
                    return Err("AWS EventStream i16 header truncated".to_string());
                }
                let val = i16::from_be_bytes([data[offset], data[offset + 1]]);
                headers.insert(name, val.to_string());
                offset += 2;
            }
            4 => {
                if offset + 4 > header_end {
                    return Err("AWS EventStream i32 header truncated".to_string());
                }
                let val = i32::from_be_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]]);
                headers.insert(name, val.to_string());
                offset += 4;
            }
            5 | 8 => {
                if offset + 8 > header_end {
                    return Err("AWS EventStream 8-byte header truncated".to_string());
                }
                offset += 8;
            }
            6 => {
                if offset + 2 > header_end {
                    return Err("AWS EventStream bytes header length truncated".to_string());
                }
                let len = u16::from_be_bytes([data[offset], data[offset + 1]]) as usize;
                offset += 2;
                if offset + len > header_end {
                    return Err("AWS EventStream bytes header exceeds bounds".to_string());
                }
                offset += len;
            }
            7 => {
                if offset + 2 > header_end {
                    return Err("AWS EventStream string header length truncated".to_string());
                }
                let len = u16::from_be_bytes([data[offset], data[offset + 1]]) as usize;
                offset += 2;
                if offset + len > header_end {
                    return Err("AWS EventStream string header exceeds bounds".to_string());
                }
                let value = String::from_utf8_lossy(&data[offset..offset + len]).to_string();
                headers.insert(name, value);
                offset += len;
            }
            9 => {
                if offset + 16 > header_end {
                    return Err("AWS EventStream uuid header truncated".to_string());
                }
                offset += 16;
            }
            other => {
                return Err(format!("AWS EventStream unknown header type {other} for {name}"));
            }
        }
    }

    let payload_bytes = &data[header_end..total_length - 4];
    let payload = if payload_bytes.is_empty() {
        None
    } else {
        let text =
            std::str::from_utf8(payload_bytes).map_err(|_| "AWS EventStream payload is not valid UTF-8".to_string())?;
        if text.trim().is_empty() {
            None
        } else {
            let parsed = serde_json::from_str::<Value>(text)
                .map_err(|e| format!("AWS EventStream payload is not valid JSON: {e}"))?;
            Some(parsed)
        }
    };

    Ok(EventStreamFrame { headers, payload })
}

/// Encode one AWS EventStream binary frame with string headers and optional JSON payload.
pub fn encode_event_frame(headers: &[(&str, &str)], payload: Option<&Value>) -> Vec<u8> {
    let mut header_bytes = Vec::new();
    for (name, value) in headers {
        let nb = name.as_bytes();
        let vb = value.as_bytes();
        header_bytes.push(nb.len() as u8);
        header_bytes.extend_from_slice(nb);
        header_bytes.push(7); // string
        header_bytes.extend_from_slice(&(vb.len() as u16).to_be_bytes());
        header_bytes.extend_from_slice(vb);
    }
    let payload_bytes = payload
        .map(|v| serde_json::to_vec(v).unwrap_or_default())
        .unwrap_or_default();
    let headers_len = header_bytes.len() as u32;
    let total_len = 16 + headers_len + payload_bytes.len() as u32;

    let mut frame = Vec::with_capacity(total_len as usize);
    frame.extend_from_slice(&total_len.to_be_bytes());
    frame.extend_from_slice(&headers_len.to_be_bytes());
    let prelude_crc = crc32(&frame[0..8]);
    frame.extend_from_slice(&prelude_crc.to_be_bytes());
    frame.extend_from_slice(&header_bytes);
    frame.extend_from_slice(&payload_bytes);
    let msg_crc = crc32(&frame);
    frame.extend_from_slice(&msg_crc.to_be_bytes());
    frame
}

#[derive(Default)]
pub struct EventStreamDecoder {
    buffer: Vec<u8>,
}

impl EventStreamDecoder {
    pub fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    pub fn push_and_drain(&mut self, chunk: &[u8]) -> Result<Vec<EventStreamFrame>, String> {
        if self.buffer.len() + chunk.len() > EVENTSTREAM_MAX_MESSAGE_BYTES {
            return Err("Kiro EventStream buffered bytes exceed protocol bound".to_string());
        }
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while self.buffer.len() >= 12 {
            let total_len =
                u32::from_be_bytes([self.buffer[0], self.buffer[1], self.buffer[2], self.buffer[3]]) as usize;
            let headers_len =
                u32::from_be_bytes([self.buffer[4], self.buffer[5], self.buffer[6], self.buffer[7]]) as usize;
            let prelude_crc = u32::from_be_bytes([self.buffer[8], self.buffer[9], self.buffer[10], self.buffer[11]]);
            if prelude_crc != crc32(&self.buffer[0..8]) {
                return Err("Kiro EventStream prelude CRC mismatch".to_string());
            }
            if !(16..=EVENTSTREAM_MAX_MESSAGE_BYTES).contains(&total_len)
                || headers_len > EVENTSTREAM_MAX_HEADERS_BYTES
                || headers_len > total_len - 16
            {
                return Err("Kiro EventStream frame bounds are invalid".to_string());
            }
            if self.buffer.len() < total_len {
                break;
            }
            let frame_bytes: Vec<u8> = self.buffer.drain(0..total_len).collect();
            frames.push(parse_event_frame(&frame_bytes)?);
        }
        Ok(frames)
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }
}

pub fn kiro_machine_id(connection: &Value) -> String {
    let psd = connection.get("providerSpecificData");
    let seed = psd
        .and_then(|d| d.get("clientId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            connection
                .get("refreshToken")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            psd.and_then(|d| d.get("profileArn"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            connection
                .get("apiKey")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            connection
                .get("accessToken")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("kiro-anonymous");

    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn build_kiro_identity_headers(connection: &Value, surface: &str) -> (String, String) {
    let version = std::env::var("KIRO_IDE_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "1.6.42".to_string());
    let machine_id = kiro_machine_id(connection);
    let identity = format!("KiroIDE-{version}-{machine_id}");
    let (api, metrics) = if surface == "streaming" {
        ("codewhispererstreaming", "E")
    } else {
        ("codewhispererruntime", "N,E")
    };
    let ua = format!(
        "aws-sdk-js/1.0.0 ua/2.1 os/windows#10.0.26200 lang/js md/nodejs#22.21.1 api/{api}#1.0.0 m/{metrics} {identity}"
    );
    let amz_ua = format!("aws-sdk-js/1.0.0 {identity}");
    (ua, amz_ua)
}

pub fn build_kiro_headers(connection: &Value, secret: &str, url: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        reqwest::header::ACCEPT,
        HeaderValue::from_static("application/vnd.amazon.eventstream"),
    );

    let (ua, amz_ua) = build_kiro_identity_headers(connection, "streaming");
    if let Ok(v) = HeaderValue::from_str(&ua) {
        headers.insert(reqwest::header::USER_AGENT, v);
    }
    if let Ok(v) = HeaderValue::from_str(&amz_ua) {
        headers.insert(HeaderName::from_static("x-amz-user-agent"), v);
    }
    headers.insert(
        HeaderName::from_static("amz-sdk-request"),
        HeaderValue::from_static("attempt=1; max=3"),
    );
    if let Ok(v) = HeaderValue::from_str(&uuid::Uuid::new_v4().to_string()) {
        headers.insert(HeaderName::from_static("amz-sdk-invocation-id"), v);
    }
    if url.contains("://codewhisperer.") {
        headers.insert(
            HeaderName::from_static("x-amz-target"),
            HeaderValue::from_static(KIRO_CODEWHISPERER_TARGET),
        );
    }

    let psd = connection.get("providerSpecificData");
    let auth_method = psd
        .and_then(|d| d.get("authMethod"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let bearer = format!("Bearer {secret}");
    if let Ok(v) = HeaderValue::from_str(&bearer) {
        headers.insert(reqwest::header::AUTHORIZATION, v);
    }
    if let Ok(v) = HeaderValue::from_str(secret) {
        headers.insert(HeaderName::from_static("x-amz-sso-bearer"), v);
    }
    if auth_method == "api_key" {
        headers.insert(
            HeaderName::from_static("tokentype"),
            HeaderValue::from_static("API_KEY"),
        );
    } else if auth_method == "external_idp" {
        headers.insert(
            HeaderName::from_static("tokentype"),
            HeaderValue::from_static("EXTERNAL_IDP"),
        );
    }
    headers.insert(
        HeaderName::from_static("x-amzn-kiro-agent-mode"),
        HeaderValue::from_static("spec"),
    );
    headers.insert(
        HeaderName::from_static("x-amzn-codewhisperer-machine-id"),
        HeaderValue::from_static("kiro-desktop"),
    );
    if let Some(profile_arn) = psd
        .and_then(|d| d.get("profileArn"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        && let Ok(v) = HeaderValue::from_str(profile_arn)
    {
        headers.insert(HeaderName::from_static("x-amzn-codewhisperer-profile-arn"), v);
    }
    headers
}

/// Auth-aware endpoint ordering matching legacy `KiroExecutor.getOrderedBaseUrls`.
/// Always tries `q.{region}.amazonaws.com` and `codewhisperer.us-east-1.amazonaws.com`
/// before the deprecated `runtime.us-east-1.kiro.dev` path gateway.
pub fn ordered_kiro_urls(connection: &Value) -> Vec<String> {
    let raw_region = connection
        .get("providerSpecificData")
        .and_then(|d| d.get("region"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("us-east-1");
    let q_region = if raw_region == "eu-central-1" {
        "eu-central-1"
    } else {
        "us-east-1"
    };
    vec![
        format!("https://q.{q_region}.amazonaws.com/generateAssistantResponse"),
        "https://codewhisperer.us-east-1.amazonaws.com/generateAssistantResponse".to_string(),
        "https://runtime.us-east-1.kiro.dev/generateAssistantResponse".to_string(),
    ]
}

fn strip_anthropic_snapshot_suffix(id: &str) -> &str {
    if id.len() > 9 {
        let bytes = id.as_bytes();
        if bytes[id.len() - 9] == b'-' && bytes[id.len() - 8..].iter().all(|b| b.is_ascii_digit()) {
            return &id[..id.len() - 9];
        }
    }
    id
}

/// Returns `(upstream_model_id, is_agentic, is_thinking)`.
/// Preserves non-Anthropic model ids (such as `qwen3-coder-next`) untouched.
pub fn normalize_kiro_model_id(model: &str) -> (String, bool, bool) {
    let mut upstream = model.trim();
    let mut is_agentic = false;
    let mut is_thinking = false;
    if let Some(stripped) = upstream.strip_suffix("-agentic") {
        is_agentic = true;
        upstream = stripped;
    }
    if let Some(stripped) = upstream.strip_suffix("-thinking") {
        is_thinking = true;
        upstream = stripped;
    }
    let lower = upstream.to_ascii_lowercase();
    let id = strip_anthropic_snapshot_suffix(&lower);
    let normalized = if id.contains("sonnet") {
        if id.contains("5.5") || id.contains("5-5") {
            "claude-sonnet-5.5"
        } else if id.contains("4.6") || id.contains("4-6") {
            "claude-sonnet-4.6"
        } else if id.contains("sonnet-5") || id.contains("sonnet.5") {
            "claude-sonnet-5"
        } else if id.contains("4.5") || id.contains("4-5") {
            "claude-sonnet-4.5"
        } else if id.contains("sonnet-4") || id.contains("sonnet.4") {
            "claude-sonnet-4"
        } else {
            "claude-sonnet-4.5"
        }
    } else if id.contains("fable") {
        "claude-fable-5"
    } else if id.contains("opus") {
        if id.contains("5.5") || id.contains("5-5") {
            "claude-opus-5.5"
        } else if id.contains("opus-5") || id.contains("opus.5") || id.contains("opus 5") {
            "claude-opus-5"
        } else if id.contains("4.8") || id.contains("4-8") {
            "claude-opus-4.8"
        } else if id.contains("4.7") || id.contains("4-7") {
            "claude-opus-4.7"
        } else if id.contains("4.5") || id.contains("4-5") {
            "claude-opus-4.5"
        } else {
            "claude-opus-4.6"
        }
    } else if id.contains("haiku") {
        if id.contains("5.5") || id.contains("5-5") {
            "claude-haiku-5.5"
        } else {
            "claude-haiku-4.5"
        }
    } else {
        upstream
    };
    (normalized.to_string(), is_agentic, is_thinking)
}

fn sanitize_tool_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(KIRO_TOOL_NAME_MAX_LENGTH));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= KIRO_TOOL_NAME_MAX_LENGTH {
            break;
        }
    }
    if out.is_empty() { "tool".to_string() } else { out }
}

fn extract_text_and_images(content: &Value) -> (String, Vec<Value>) {
    match content {
        Value::String(s) => (s.clone(), Vec::new()),
        Value::Array(blocks) => {
            let mut texts = Vec::new();
            let mut images = Vec::new();
            for block in blocks {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "text" || (kind.is_empty() && block.get("text").is_some()) {
                    if let Some(t) = block.get("text").and_then(Value::as_str) {
                        texts.push(t.to_string());
                    }
                } else if kind == "image_url" {
                    let url = block
                        .get("image_url")
                        .and_then(|v| v.get("url"))
                        .or_else(|| block.get("image_url"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some((mime, data)) = url.strip_prefix("data:").and_then(|r| r.split_once(";base64,")) {
                        let format = mime.split('/').nth(1).unwrap_or("png");
                        images.push(json!({ "format": format, "source": { "bytes": data } }));
                    } else if !url.is_empty() {
                        texts.push(format!("[Image: {url}]"));
                    }
                }
            }
            (texts.join("\n"), images)
        }
        _ => (String::new(), Vec::new()),
    }
}

/// Convert an OpenAI Chat Completions request body into Kiro's `conversationState` payload.
pub fn openai_to_kiro_request(openai_body: &Value, model: &str, connection: &Value) -> Value {
    let (upstream_model, _is_agentic, is_thinking) = normalize_kiro_model_id(model);

    let mut turns: Vec<Value> = Vec::new();
    let mut pending_user_text: Vec<String> = Vec::new();
    let mut pending_user_images: Vec<Value> = Vec::new();
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let mut pending_assistant_text: Vec<String> = Vec::new();
    let mut pending_tool_uses: Vec<Value> = Vec::new();
    let mut current_role: Option<&str> = None;

    let flush = |role: Option<&str>,
                 turns: &mut Vec<Value>,
                 u_text: &mut Vec<String>,
                 u_imgs: &mut Vec<Value>,
                 u_tools: &mut Vec<Value>,
                 a_text: &mut Vec<String>,
                 a_tools: &mut Vec<Value>| {
        match role {
            Some("user") => {
                let mut content = u_text.join("\n\n").trim().to_string();
                if content.is_empty() {
                    content = if !u_tools.is_empty() {
                        "Tool results provided.".to_string()
                    } else {
                        "...".to_string()
                    };
                }
                let mut user_msg = json!({
                    "content": content,
                    "modelId": upstream_model,
                });
                if !u_imgs.is_empty() {
                    user_msg["images"] = Value::Array(std::mem::take(u_imgs));
                }
                if !u_tools.is_empty() {
                    user_msg["userInputMessageContext"] = json!({
                        "toolResults": std::mem::take(u_tools),
                    });
                }
                u_text.clear();
                turns.push(json!({ "userInputMessage": user_msg }));
            }
            Some("assistant") => {
                let mut content = a_text.join("\n\n").trim().to_string();
                if content.is_empty() {
                    content = "...".to_string();
                }
                let mut asst_msg = json!({ "content": content });
                if !a_tools.is_empty() {
                    asst_msg["toolUses"] = Value::Array(std::mem::take(a_tools));
                }
                a_text.clear();
                turns.push(json!({ "assistantResponseMessage": asst_msg }));
            }
            _ => {}
        }
    };

    for msg in openai_body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let raw_role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        let normalized_role = if raw_role == "system" || raw_role == "developer" || raw_role == "tool" {
            "user"
        } else if raw_role == "assistant" {
            "assistant"
        } else {
            "user"
        };
        if current_role.is_some() && current_role != Some(normalized_role) {
            flush(
                current_role,
                &mut turns,
                &mut pending_user_text,
                &mut pending_user_images,
                &mut pending_tool_results,
                &mut pending_assistant_text,
                &mut pending_tool_uses,
            );
        }
        current_role = Some(normalized_role);

        if normalized_role == "user" {
            if raw_role == "tool" {
                let tool_use_id = msg
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let (text, _) = extract_text_and_images(msg.get("content").unwrap_or(&Value::Null));
                let is_error = msg.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                    || msg.get("status").and_then(Value::as_str) == Some("error");
                pending_tool_results.push(json!({
                    "toolUseId": tool_use_id,
                    "status": if is_error { "error" } else { "success" },
                    "content": [{ "text": text }],
                }));
            } else {
                let (text, imgs) = extract_text_and_images(msg.get("content").unwrap_or(&Value::Null));
                if !imgs.is_empty() {
                    pending_user_images.extend(imgs);
                }
                if !text.is_empty() {
                    if raw_role == "system" || raw_role == "developer" {
                        pending_user_text.push(format!("<instructions>\n{text}\n</instructions>"));
                    } else {
                        pending_user_text.push(text);
                    }
                }
            }
        } else {
            let (text, _) = extract_text_and_images(msg.get("content").unwrap_or(&Value::Null));
            if !text.trim().is_empty() {
                pending_assistant_text.push(text.trim().to_string());
            }
            if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
                for tc in tool_calls {
                    let id = tc
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                    let func = tc.get("function");
                    let name = func
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let input = match func.and_then(|f| f.get("arguments")) {
                        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
                        Some(v @ Value::Object(_)) => v.clone(),
                        _ => json!({}),
                    };
                    pending_tool_uses.push(json!({
                        "toolUseId": id,
                        "name": sanitize_tool_name(name),
                        "input": input,
                    }));
                }
            }
        }
    }
    flush(
        current_role,
        &mut turns,
        &mut pending_user_text,
        &mut pending_user_images,
        &mut pending_tool_results,
        &mut pending_assistant_text,
        &mut pending_tool_uses,
    );

    if is_thinking && let Some(first_user) = turns.iter_mut().find_map(|t| t.get_mut("userInputMessage")) {
        let existing = first_user
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        first_user["content"] = json!(format!(
            "<thinking_mode>enabled</thinking_mode>\n<max_thinking_length>{KIRO_THINKING_BUDGET_DEFAULT}</max_thinking_length>\n\n{existing}"
        ));
    }

    // Pop last userInputMessage as currentMessage; keep history alternating.
    let mut current_turn = None;
    if let Some(pos) = turns.iter().rposition(|t| t.get("userInputMessage").is_some()) {
        current_turn = Some(turns.remove(pos));
    }
    let mut current_msg = current_turn
        .and_then(|mut t| t.get_mut("userInputMessage").map(Value::take))
        .unwrap_or_else(|| json!({ "content": "Continue", "modelId": upstream_model }));

    if let Some(obj) = current_msg.as_object_mut() {
        obj.insert("modelId".into(), json!(upstream_model));
        obj.insert("origin".into(), json!("AI_EDITOR"));
    }

    // Ensure history starts with userInputMessage and ends with assistantResponseMessage.
    while turns.first().is_some_and(|t| t.get("userInputMessage").is_none()) {
        turns.remove(0);
    }
    while turns
        .last()
        .is_some_and(|t| t.get("assistantResponseMessage").is_none())
    {
        turns.pop();
    }

    let tool_specs: Vec<Value> = openai_body
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    let func = tool.get("function")?;
                    let name = func.get("name").and_then(Value::as_str)?;
                    if name.trim().is_empty() {
                        return None;
                    }
                    let desc_raw = func.get("description").and_then(Value::as_str).unwrap_or("Tool");
                    let desc: String = desc_raw.chars().take(KIRO_TOOL_DESCRIPTION_MAX_LENGTH).collect();
                    let params = func
                        .get("parameters")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                    Some(json!({
                        "toolSpecification": {
                            "name": sanitize_tool_name(name),
                            "description": if desc.is_empty() { "Tool".to_string() } else { desc },
                            "inputSchema": { "json": params },
                        }
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    if !tool_specs.is_empty() {
        let ctx = current_msg.as_object_mut().and_then(|o| {
            o.entry("userInputMessageContext")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        });
        if let Some(ctx) = ctx {
            ctx.insert("tools".into(), Value::Array(tool_specs));
        }
    }

    let psd = connection.get("providerSpecificData");
    let auth_method = psd
        .and_then(|d| d.get("authMethod"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let explicit_arn = psd
        .and_then(|d| d.get("profileArn"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let account_bound = matches!(auth_method, "api_key" | "idc" | "external_idp");
    let profile_arn: Option<&str> = if account_bound || explicit_arn.is_some() {
        explicit_arn
    } else if auth_method == "google" || auth_method == "github" {
        Some(KIRO_DEFAULT_SOCIAL_PROFILE_ARN)
    } else {
        Some(KIRO_DEFAULT_BUILDER_ID_PROFILE_ARN)
    };

    let mut payload = json!({
        "conversationState": {
            "chatTriggerType": "MANUAL",
            "conversationId": uuid::Uuid::new_v4().to_string(),
            "currentMessage": {
                "userInputMessage": current_msg,
            },
            "history": turns,
        }
    });
    if let Some(arn) = profile_arn {
        payload["profileArn"] = json!(arn);
    }

    let max_tokens = openai_body
        .get("max_tokens")
        .or_else(|| openai_body.get("max_completion_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(32000);
    let mut inference = Map::new();
    inference.insert("maxTokens".into(), json!(max_tokens));
    if let Some(temp) = openai_body.get("temperature") {
        inference.insert("temperature".into(), temp.clone());
    }
    if let Some(top_p) = openai_body.get("top_p") {
        inference.insert("topP".into(), top_p.clone());
    }
    payload["inferenceConfig"] = Value::Object(inference);

    payload
}

#[derive(Debug, Clone)]
struct KiroToolAcc {
    id: String,
    name: String,
    input: String,
}

pub struct KiroStreamState {
    decoder: EventStreamDecoder,
    id: String,
    created: i64,
    model: String,
    pub content: String,
    pub reasoning: String,
    tools: Vec<KiroToolAcc>,
    in_thinking: bool,
    pub stop_reason: Option<String>,
    pub prompt_tokens: i64,
    pub cached_tokens: i64,
    pub completion_tokens: i64,
    pub has_native_usage: bool,
    estimated_prompt_tokens: i64,
}

impl KiroStreamState {
    pub fn new(model: &str, estimated_prompt_tokens: i64) -> Self {
        Self {
            decoder: EventStreamDecoder::new(),
            id: format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
            created: chrono::Utc::now().timestamp(),
            model: model.to_string(),
            content: String::new(),
            reasoning: String::new(),
            tools: Vec::new(),
            in_thinking: false,
            stop_reason: None,
            prompt_tokens: 0,
            cached_tokens: 0,
            completion_tokens: 0,
            has_native_usage: false,
            estimated_prompt_tokens,
        }
    }

    fn make_chunk(&self, delta: Value, finish_reason: Option<&str>, usage: Option<Value>) -> Value {
        let mut chunk = json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created,
            "model": self.model,
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish_reason,
            }],
        });
        if let Some(u) = usage {
            chunk["usage"] = u;
        }
        chunk
    }

    fn read_token_usage(&mut self, obj: &Value) {
        if let Some(cached) = obj
            .get("cacheReadInputTokens")
            .or_else(|| obj.get("cached_tokens"))
            .and_then(Value::as_i64)
        {
            self.cached_tokens = cached;
        }
        let prompt = obj
            .get("uncachedInputTokens")
            .and_then(Value::as_i64)
            .map(|uncached| uncached + self.cached_tokens)
            .or_else(|| {
                obj.get("inputTokens")
                    .or_else(|| obj.get("prompt_tokens"))
                    .and_then(Value::as_i64)
            })
            .map(|prompt| prompt.max(self.cached_tokens));
        let completion = obj
            .get("outputTokens")
            .or_else(|| obj.get("completion_tokens"))
            .and_then(Value::as_i64);
        if prompt.is_some() || completion.is_some() {
            if let Some(p) = prompt {
                self.prompt_tokens = p;
            }
            if let Some(c) = completion {
                self.completion_tokens = c;
            }
            self.has_native_usage = true;
        }
    }

    fn process_frame(&mut self, frame: EventStreamFrame) -> Result<Vec<Value>, String> {
        let msg_type = frame.headers.get(":message-type").map(String::as_str).unwrap_or("");
        if msg_type == "error" || msg_type == "exception" {
            let msg = frame
                .payload
                .as_ref()
                .and_then(|p| p.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Kiro upstream EventStream error");
            return Err(msg.to_string());
        }

        let event_type = frame.headers.get(":event-type").map(String::as_str).unwrap_or("");
        let payload = frame.payload.unwrap_or(Value::Null);
        let mut out = Vec::new();

        match event_type {
            "assistantResponseEvent" => {
                if let Some(raw_text) = payload.get("content").and_then(Value::as_str) {
                    let mut remaining = raw_text;
                    while !remaining.is_empty() {
                        if self.in_thinking {
                            if let Some(end) = remaining.find("</thinking>") {
                                let think_part = &remaining[..end];
                                if !think_part.is_empty() {
                                    self.reasoning.push_str(think_part);
                                    out.push(self.make_chunk(json!({ "reasoning_content": think_part }), None, None));
                                }
                                self.in_thinking = false;
                                remaining = remaining[end + 11..]
                                    .strip_prefix('\n')
                                    .unwrap_or(&remaining[end + 11..]);
                            } else {
                                self.reasoning.push_str(remaining);
                                out.push(self.make_chunk(json!({ "reasoning_content": remaining }), None, None));
                                break;
                            }
                        } else if let Some(start) = remaining.find("<thinking>") {
                            let before = &remaining[..start];
                            if !before.is_empty() {
                                self.content.push_str(before);
                                out.push(self.make_chunk(json!({ "content": before }), None, None));
                            }
                            self.in_thinking = true;
                            remaining = &remaining[start + 10..];
                        } else {
                            self.content.push_str(remaining);
                            out.push(self.make_chunk(json!({ "content": remaining }), None, None));
                            break;
                        }
                    }
                }
            }
            "reasoningContentEvent" => {
                let inner = payload.get("reasoningContentEvent").unwrap_or(&payload);
                let text = inner
                    .as_str()
                    .or_else(|| inner.get("text").and_then(Value::as_str))
                    .or_else(|| inner.get("content").and_then(Value::as_str))
                    .unwrap_or("");
                if !text.is_empty() {
                    self.reasoning.push_str(text);
                    out.push(self.make_chunk(json!({ "reasoning_content": text }), None, None));
                }
            }
            "codeEvent" => {
                if let Some(text) = payload.get("content").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    self.content.push_str(text);
                    out.push(self.make_chunk(json!({ "content": text }), None, None));
                }
            }
            "toolUseEvent" => {
                let items: Vec<&Value> = match &payload {
                    Value::Array(arr) => arr.iter().collect(),
                    v if !v.is_null() => vec![v],
                    _ => Vec::new(),
                };
                for item in items {
                    let name = item.get("name").and_then(Value::as_str).unwrap_or("").trim();
                    if name.is_empty() {
                        continue;
                    }
                    let id = item
                        .get("toolUseId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("call_{}_{}", self.created, self.tools.len() + 1));
                    let input_str = match item.get("input") {
                        Some(Value::String(s)) => s.clone(),
                        Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_default(),
                        _ => String::new(),
                    };
                    if let Some(existing) = self.tools.iter_mut().find(|t| t.id == id) {
                        existing.input.push_str(&input_str);
                    } else {
                        self.tools.push(KiroToolAcc {
                            id,
                            name: name.to_string(),
                            input: input_str,
                        });
                    }
                }
            }
            "messageStopEvent" => {
                if let Some(reason) = payload
                    .get("stopReason")
                    .or_else(|| payload.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.stop_reason = Some(reason.to_string());
                }
            }
            "metadataEvent" | "MetadataEvent" | "messageMetadataEvent" => {
                let meta = payload
                    .get("metadataEvent")
                    .or_else(|| payload.get("metadata"))
                    .unwrap_or(&payload);
                if let Some(reason) = meta
                    .get("stopReason")
                    .or_else(|| meta.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.stop_reason = Some(reason.to_string());
                }
                let usage_obj = meta.get("tokenUsage").unwrap_or(meta);
                self.read_token_usage(usage_obj);
            }
            "metricsEvent" => {
                let metrics = payload.get("metricsEvent").unwrap_or(&payload);
                self.read_token_usage(metrics);
            }
            _ => {}
        }
        Ok(out)
    }

    pub fn process_bytes(&mut self, chunk: &[u8]) -> Result<Vec<Value>, String> {
        let frames = self.decoder.push_and_drain(chunk)?;
        let mut out = Vec::new();
        for frame in frames {
            out.extend(self.process_frame(frame)?);
        }
        Ok(out)
    }

    pub fn finalize_usage(&mut self) {
        if !self.has_native_usage && (!self.content.is_empty() || !self.reasoning.is_empty() || !self.tools.is_empty())
        {
            let output_bytes = self.content.len() + self.reasoning.len();
            self.prompt_tokens = self.estimated_prompt_tokens.max(1);
            self.completion_tokens = if output_bytes > 0 {
                ((output_bytes as i64) / 4).max(1)
            } else {
                0
            };
        }
    }

    pub fn finish_reason(&self) -> &'static str {
        if !self.tools.is_empty() {
            "tool_calls"
        } else if matches!(
            self.stop_reason.as_deref(),
            Some("max_tokens" | "model_context_window_exceeded")
        ) {
            "length"
        } else {
            "stop"
        }
    }

    pub fn finish_chunks(&mut self) -> Result<Vec<Value>, String> {
        if !self.decoder.is_empty() {
            return Err("Kiro EventStream ended with an incomplete frame".to_string());
        }
        self.finalize_usage();
        let mut out = Vec::new();
        if !self.tools.is_empty() {
            let tool_deltas: Vec<Value> = self
                .tools
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    json!({
                        "index": i,
                        "id": t.id,
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "arguments": if t.input.is_empty() { "{}" } else { &t.input },
                        }
                    })
                })
                .collect();
            out.push(self.make_chunk(json!({ "tool_calls": tool_deltas }), None, None));
        }
        let usage = json!({
            "prompt_tokens": self.prompt_tokens,
            "prompt_tokens_details": { "cached_tokens": self.cached_tokens },
            "completion_tokens": self.completion_tokens,
            "total_tokens": self.prompt_tokens + self.completion_tokens,
        });
        out.push(self.make_chunk(json!({}), Some(self.finish_reason()), Some(usage)));
        Ok(out)
    }

    pub fn into_openai_response(mut self) -> Result<Value, String> {
        if !self.decoder.is_empty() {
            return Err("Kiro EventStream ended with an incomplete frame".to_string());
        }
        self.finalize_usage();
        let mut message = Map::new();
        message.insert("role".into(), json!("assistant"));
        if self.content.is_empty() && !self.tools.is_empty() {
            message.insert("content".into(), Value::Null);
        } else {
            message.insert("content".into(), json!(self.content));
        }
        if !self.reasoning.is_empty() {
            message.insert("reasoning_content".into(), json!(self.reasoning));
        }
        if !self.tools.is_empty() {
            let calls: Vec<Value> = self
                .tools
                .iter()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "arguments": if t.input.is_empty() { "{}" } else { &t.input },
                        }
                    })
                })
                .collect();
            message.insert("tool_calls".into(), Value::Array(calls));
        }
        let finish = self.finish_reason();
        Ok(json!({
            "id": self.id,
            "object": "chat.completion",
            "created": self.created,
            "model": self.model,
            "choices": [{
                "index": 0,
                "message": Value::Object(message),
                "finish_reason": finish,
            }],
            "usage": {
                "prompt_tokens": self.prompt_tokens,
                "prompt_tokens_details": { "cached_tokens": self.cached_tokens },
                "completion_tokens": self.completion_tokens,
                "total_tokens": self.prompt_tokens + self.completion_tokens,
            },
        }))
    }
}

/// Decode a complete buffered AWS EventStream response from Kiro into an OpenAI chat completion.
pub fn decode_response_to_openai(raw: &[u8], model: &str, estimated_prompt_tokens: i64) -> Result<Value, String> {
    let mut state = KiroStreamState::new(model, estimated_prompt_tokens);
    let _ = state.process_bytes(raw)?;
    state.into_openai_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn eventstream_roundtrip_and_chunked_decode() {
        let f1 = encode_event_frame(
            &[(":message-type", "event"), (":event-type", "assistantResponseEvent")],
            Some(&json!({ "content": "Hello " })),
        );
        let f2 = encode_event_frame(
            &[(":message-type", "event"), (":event-type", "assistantResponseEvent")],
            Some(&json!({ "content": "world!" })),
        );
        let mut combined = f1;
        combined.extend_from_slice(&f2);

        let mut decoder = EventStreamDecoder::new();
        let mut got = Vec::new();
        for chunk in combined.chunks(7) {
            got.extend(decoder.push_and_drain(chunk).expect("valid frame"));
        }
        assert!(decoder.is_empty());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].payload.as_ref().unwrap()["content"], "Hello ");
        assert_eq!(got[1].payload.as_ref().unwrap()["content"], "world!");
    }

    #[test]
    fn eventstream_rejects_corrupt_crc() {
        let mut frame = encode_event_frame(
            &[(":message-type", "event"), (":event-type", "assistantResponseEvent")],
            Some(&json!({ "content": "hi" })),
        );
        let last = frame.len() - 1;
        frame[last] ^= 0xFF;
        assert!(parse_event_frame(&frame).is_err());
    }

    #[test]
    fn kiro_model_normalization_preserves_qwen_and_folds_claude() {
        assert_eq!(
            normalize_kiro_model_id("qwen3-coder-next"),
            ("qwen3-coder-next".to_string(), false, false)
        );
        assert_eq!(
            normalize_kiro_model_id("claude-sonnet-4-5-20250929"),
            ("claude-sonnet-4.5".to_string(), false, false)
        );
        assert_eq!(
            normalize_kiro_model_id("claude-sonnet-4.5-thinking-agentic"),
            ("claude-sonnet-4.5".to_string(), true, true)
        );
    }

    #[test]
    fn openai_to_kiro_request_alternates_and_attaches_tools() {
        let body = json!({
            "messages": [
                { "role": "system", "content": "Be concise." },
                { "role": "user", "content": "Hi" },
                { "role": "assistant", "content": "Hello!" },
                { "role": "user", "content": "Run tool" }
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "my.tool",
                    "description": "Does a thing",
                    "parameters": { "type": "object", "properties": {} }
                }
            }],
            "temperature": 0.2
        });
        let conn = json!({
            "providerSpecificData": { "authMethod": "builder-id", "region": "us-east-1" }
        });
        let req = openai_to_kiro_request(&body, "qwen3-coder-next", &conn);
        let cs = &req["conversationState"];
        assert_eq!(cs["chatTriggerType"], "MANUAL");
        assert_eq!(cs["currentMessage"]["userInputMessage"]["modelId"], "qwen3-coder-next");
        assert_eq!(cs["currentMessage"]["userInputMessage"]["origin"], "AI_EDITOR");
        assert_eq!(cs["history"].as_array().unwrap().len(), 2);
        assert!(cs["history"][0].get("userInputMessage").is_some());
        assert!(cs["history"][1].get("assistantResponseMessage").is_some());
        assert_eq!(
            cs["currentMessage"]["userInputMessage"]["userInputMessageContext"]["tools"][0]["toolSpecification"]["name"],
            "my_tool"
        );
        assert_eq!(req["profileArn"], KIRO_DEFAULT_BUILDER_ID_PROFILE_ARN);
        assert_eq!(req["inferenceConfig"]["temperature"], 0.2);
    }

    #[test]
    fn decode_response_handles_text_reasoning_tools_and_usage() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&encode_event_frame(
            &[(":message-type", "event"), (":event-type", "reasoningContentEvent")],
            Some(&json!({ "text": "thinking..." })),
        ));
        raw.extend_from_slice(&encode_event_frame(
            &[(":message-type", "event"), (":event-type", "assistantResponseEvent")],
            Some(&json!({ "content": "Answer" })),
        ));
        raw.extend_from_slice(&encode_event_frame(
            &[(":message-type", "event"), (":event-type", "toolUseEvent")],
            Some(&json!({ "toolUseId": "t1", "name": "lookup", "input": "{\"q\":\"x\"}" })),
        ));
        raw.extend_from_slice(&encode_event_frame(
            &[(":message-type", "event"), (":event-type", "metadataEvent")],
            Some(&json!({
                "tokenUsage": {
                    "uncachedInputTokens": 10,
                    "cacheReadInputTokens": 2,
                    "outputTokens": 5,
                }
            })),
        ));

        let resp = decode_response_to_openai(&raw, "kr/qwen3-coder-next", 10).unwrap();
        assert_eq!(resp["choices"][0]["message"]["content"], "Answer");
        assert_eq!(resp["choices"][0]["message"]["reasoning_content"], "thinking...");
        assert_eq!(
            resp["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "lookup"
        );
        assert_eq!(resp["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(resp["usage"]["prompt_tokens"], 12);
        assert_eq!(resp["usage"]["prompt_tokens_details"]["cached_tokens"], 2);
        assert_eq!(resp["usage"]["completion_tokens"], 5);
    }

    #[test]
    fn decode_response_surfaces_eventstream_exception() {
        let raw = encode_event_frame(
            &[(":message-type", "exception")],
            Some(&json!({ "message": "AccessDenied" })),
        );
        let err = decode_response_to_openai(&raw, "kr/qwen3-coder-next", 1).unwrap_err();
        assert_eq!(err, "AccessDenied");
    }
}
