//! Format translation between the client-facing APIs (OpenAI chat completions, Claude
//! Messages, OpenAI Responses) and the upstream provider formats (OpenAI, Claude, Gemini).
//!
//! The port keeps the shape of the legacy `open-sse/translator` pipeline: one function per
//! (source, target) pair, operating on `serde_json::Value`, plus line-level SSE transforms.

use serde_json::{Map, Value, json};

fn text_of_content(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| {
                block
                    .get("text")
                    .and_then(Value::as_str)
                    .or_else(|| block.get("content").and_then(Value::as_str))
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn parse_arguments(raw: &Value) -> Value {
    match raw {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| json!({})),
        Value::Object(_) => raw.clone(),
        _ => json!({}),
    }
}

fn claude_content_blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::String(text) => vec![json!({ "type": "text", "text": text })],
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => Some(json!({
                    "type": "text",
                    "text": block.get("text").and_then(Value::as_str).unwrap_or(""),
                })),
                Some("image_url") => {
                    let url = block
                        .get("image_url")
                        .and_then(|v| v.get("url"))
                        .or_else(|| block.get("image_url"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    Some(json!({
                        "type": "image",
                        "source": { "type": "url", "url": url },
                    }))
                }
                Some("image") => {
                    let source = block.get("source").cloned().unwrap_or_else(|| json!({}));
                    Some(json!({ "type": "image", "source": source }))
                }
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

/// OpenAI chat completions request -> Claude Messages request.
pub fn openai_to_claude_request(body: &Value, target_model: &str) -> Value {
    let mut system_parts: Vec<Value> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();

    for message in body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("user");
        match role {
            "system" | "developer" => {
                let text = text_of_content(message.get("content").unwrap_or(&Value::Null));
                if !text.is_empty() {
                    system_parts.push(json!({ "type": "text", "text": text }));
                }
            }
            "tool" => {
                let tool_call_id = message.get("tool_call_id").and_then(Value::as_str).unwrap_or("");
                let text = text_of_content(message.get("content").unwrap_or(&Value::Null));
                messages.push(json!({
                    "role": "user",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": tool_call_id,
                        "content": text,
                    }],
                }));
            }
            "assistant" => {
                let mut blocks = claude_content_blocks(message.get("content").unwrap_or(&Value::Null));
                if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for call in tool_calls {
                        let function = call.get("function").cloned().unwrap_or_else(|| json!({}));
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": call.get("id").and_then(Value::as_str).unwrap_or(""),
                            "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                            "input": parse_arguments(function.get("arguments").unwrap_or(&Value::Null)),
                        }));
                    }
                }
                if !blocks.is_empty() {
                    messages.push(json!({ "role": "assistant", "content": blocks }));
                }
            }
            _ => {
                let blocks = claude_content_blocks(message.get("content").unwrap_or(&Value::Null));
                if !blocks.is_empty() {
                    messages.push(json!({ "role": "user", "content": blocks }));
                }
            }
        }
    }

    let mut out = Map::new();
    out.insert("model".into(), json!(target_model));
    out.insert("messages".into(), Value::Array(messages));
    if !system_parts.is_empty() {
        out.insert("system".into(), Value::Array(system_parts));
    }
    out.insert(
        "max_tokens".into(),
        body.get("max_tokens")
            .or_else(|| body.get("max_completion_tokens"))
            .cloned()
            .unwrap_or(json!(4096)),
    );
    if let Some(stream) = body.get("stream") {
        out.insert("stream".into(), stream.clone());
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = body.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    if let Some(stop) = body.get("stop") {
        match stop {
            Value::String(text) => {
                out.insert("stop_sequences".into(), json!([text]));
            }
            Value::Array(_) => {
                out.insert("stop_sequences".into(), stop.clone());
            }
            _ => {}
        }
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let converted: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let function = tool.get("function")?;
                Some(json!({
                    "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                    "description": function.get("description").and_then(Value::as_str).unwrap_or(""),
                    "input_schema": function.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                }))
            })
            .collect();
        if !converted.is_empty() {
            out.insert("tools".into(), Value::Array(converted));
        }
    }
    if let Some(choice) = body.get("tool_choice") {
        let mapped = match choice {
            Value::String(s) if s == "auto" => Some(json!({ "type": "auto" })),
            Value::String(s) if s == "required" => Some(json!({ "type": "any" })),
            Value::String(s) if s == "none" => Some(json!({ "type": "none" })),
            Value::Object(_) => choice
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .map(|name| json!({ "type": "tool", "name": name })),
            _ => None,
        };
        if let Some(value) = mapped {
            out.insert("tool_choice".into(), value);
        }
    }
    Value::Object(out)
}

/// Claude Messages response -> OpenAI chat completion response.
pub fn claude_to_openai_response(body: &Value, model: &str) -> Value {
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for block in body
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(chunk) = block.get("text").and_then(Value::as_str) {
                    text.push_str(chunk);
                }
            }
            Some("tool_use") => {
                tool_calls.push(json!({
                    "id": block.get("id").and_then(Value::as_str).unwrap_or(""),
                    "type": "function",
                    "function": {
                        "name": block.get("name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": serde_json::to_string(block.get("input").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".to_string()),
                    },
                }));
            }
            _ => {}
        }
    }
    let finish_reason = match body.get("stop_reason").and_then(Value::as_str) {
        Some("max_tokens") => "length",
        Some("tool_use") => "tool_calls",
        _ => "stop",
    };
    let usage = body.get("usage").cloned().unwrap_or_else(|| json!({}));
    let cached_tokens = usage
        .get("cache_read_input_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let cache_creation_tokens = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let input_tokens =
        usage.get("input_tokens").and_then(Value::as_i64).unwrap_or(0) + cached_tokens + cache_creation_tokens;
    let output_tokens = usage.get("output_tokens").and_then(Value::as_i64).unwrap_or(0);

    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    if text.is_empty() && !tool_calls.is_empty() {
        message.insert("content".into(), Value::Null);
    } else {
        message.insert("content".into(), json!(text));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".into(), Value::Array(tool_calls));
    }

    json!({
        "id": format!("chatcmpl-{}", body.get("id").and_then(Value::as_str).unwrap_or("claude")),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason,
        }],
        "usage": {
            "prompt_tokens": input_tokens,
            "prompt_tokens_details": {
                "cached_tokens": cached_tokens,
                "cache_creation_tokens": cache_creation_tokens,
            },
            "completion_tokens": output_tokens,
            "total_tokens": input_tokens + output_tokens,
        },
    })
}

/// OpenAI chat completions request -> Gemini `generateContent` request.
pub fn openai_to_gemini_request(body: &Value) -> Value {
    let mut contents: Vec<Value> = Vec::new();
    let mut system_parts: Vec<Value> = Vec::new();

    for message in body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = message.get("content").cloned().unwrap_or(Value::Null);
        match role {
            "system" | "developer" => {
                let text = text_of_content(&content);
                if !text.is_empty() {
                    system_parts.push(json!({ "text": text }));
                }
            }
            "tool" => {
                contents.push(json!({
                    "role": "user",
                    "parts": [{
                        "functionResponse": {
                            "name": message.get("name").and_then(Value::as_str).unwrap_or("tool"),
                            "response": { "content": text_of_content(&content) },
                        }
                    }],
                }));
            }
            "assistant" => {
                let mut parts: Vec<Value> = Vec::new();
                let text = text_of_content(&content);
                if !text.is_empty() {
                    parts.push(json!({ "text": text }));
                }
                if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for call in tool_calls {
                        let function = call.get("function").cloned().unwrap_or_else(|| json!({}));
                        parts.push(json!({
                            "functionCall": {
                                "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                                "args": parse_arguments(function.get("arguments").unwrap_or(&Value::Null)),
                            }
                        }));
                    }
                }
                if !parts.is_empty() {
                    contents.push(json!({ "role": "model", "parts": parts }));
                }
            }
            _ => {
                let mut parts: Vec<Value> = Vec::new();
                match &content {
                    Value::String(text) => parts.push(json!({ "text": text })),
                    Value::Array(blocks) => {
                        for block in blocks {
                            match block.get("type").and_then(Value::as_str) {
                                Some("text") => parts
                                    .push(json!({ "text": block.get("text").and_then(Value::as_str).unwrap_or("") })),
                                Some("image_url") => {
                                    let url = block
                                        .get("image_url")
                                        .and_then(|v| v.get("url"))
                                        .or_else(|| block.get("image_url"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    if let Some((mime, data)) =
                                        url.strip_prefix("data:").and_then(|rest| rest.split_once(";base64,"))
                                    {
                                        parts.push(json!({ "inlineData": { "mimeType": mime, "data": data } }));
                                    } else if !url.is_empty() {
                                        parts.push(json!({ "fileData": { "fileUri": url } }));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                if !parts.is_empty() {
                    contents.push(json!({ "role": "user", "parts": parts }));
                }
            }
        }
    }

    let mut out = Map::new();
    out.insert("contents".into(), Value::Array(contents));
    if !system_parts.is_empty() {
        out.insert("systemInstruction".into(), json!({ "parts": system_parts }));
    }
    let mut generation = Map::new();
    for (source, target) in [
        ("temperature", "temperature"),
        ("top_p", "topP"),
        ("max_tokens", "maxOutputTokens"),
        ("max_completion_tokens", "maxOutputTokens"),
        ("top_k", "topK"),
    ] {
        if let Some(value) = body.get(source) {
            generation.insert(target.into(), value.clone());
        }
    }
    if let Some(stop) = body.get("stop") {
        let list = match stop {
            Value::String(s) => vec![json!(s)],
            Value::Array(items) => items.clone(),
            _ => vec![],
        };
        if !list.is_empty() {
            generation.insert("stopSequences".into(), Value::Array(list));
        }
    }
    if let Some(rf) = body
        .get("response_format")
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        && (rf == "json_object" || rf == "json_schema")
    {
        generation.insert("responseMimeType".into(), json!("application/json"));
    }
    if !generation.is_empty() {
        out.insert("generationConfig".into(), Value::Object(generation));
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let declarations: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let function = tool.get("function")?;
                Some(json!({
                    "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                    "description": function.get("description").and_then(Value::as_str).unwrap_or(""),
                    "parameters": function.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                }))
            })
            .collect();
        if !declarations.is_empty() {
            out.insert("tools".into(), json!([{ "functionDeclarations": declarations }]));
        }
    }
    Value::Object(out)
}

/// Gemini `generateContent` response -> OpenAI chat completion response.
pub fn gemini_to_openai_response(body: &Value, model: &str) -> Value {
    let Some(candidate) = body
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .cloned()
    else {
        return json!({
            "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
            "object": "chat.completion",
            "created": chrono::Utc::now().timestamp(),
            "model": model,
            "choices": [],
        });
    };
    let parts = candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for part in parts {
        if let Some(chunk) = part.get("text").and_then(Value::as_str) {
            text.push_str(chunk);
        }
        if let Some(call) = part.get("functionCall") {
            tool_calls.push(json!({
                "id": format!("call_{}", uuid::Uuid::new_v4().simple()),
                "type": "function",
                "function": {
                    "name": call.get("name").and_then(Value::as_str).unwrap_or(""),
                    "arguments": serde_json::to_string(call.get("args").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".to_string()),
                },
            }));
        }
    }
    let finish_reason = match candidate.get("finishReason").and_then(Value::as_str) {
        Some("MAX_TOKENS") => "length",
        _ if !tool_calls.is_empty() => "tool_calls",
        _ => "stop",
    };
    let usage = body.get("usageMetadata").cloned().unwrap_or_else(|| json!({}));
    let cached_tokens = usage
        .get("cachedContentTokenCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let prompt_tokens = usage
        .get("promptTokenCount")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(cached_tokens);
    let completion_tokens = usage.get("candidatesTokenCount").and_then(Value::as_i64).unwrap_or(0);

    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    if text.is_empty() && !tool_calls.is_empty() {
        message.insert("content".into(), Value::Null);
    } else {
        message.insert("content".into(), json!(text));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".into(), Value::Array(tool_calls));
    }

    json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason,
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "prompt_tokens_details": { "cached_tokens": cached_tokens },
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens,
        },
    })
}

/// Claude Messages request (client) -> OpenAI chat completions request (internal).
pub fn claude_request_to_openai(body: &Value, target_model: &str) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(system) = body.get("system") {
        let text = text_of_content(system);
        if !text.is_empty() {
            messages.push(json!({ "role": "system", "content": text }));
        }
    }
    for message in body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = message.get("content").cloned().unwrap_or(Value::Null);
        match content {
            Value::String(text) => {
                messages.push(json!({ "role": role, "content": text }));
            }
            Value::Array(blocks) => {
                if role == "assistant" {
                    let mut text = String::new();
                    let mut reasoning = String::new();
                    let mut tool_calls = Vec::new();
                    for block in &blocks {
                        match block.get("type").and_then(Value::as_str) {
                            Some("text") => text.push_str(block.get("text").and_then(Value::as_str).unwrap_or("")),
                            Some("thinking") => {
                                reasoning.push_str(block.get("thinking").and_then(Value::as_str).unwrap_or(""))
                            }
                            Some("tool_use") => tool_calls.push(json!({
                                "id": block.get("id").and_then(Value::as_str).unwrap_or(""),
                                "type": "function",
                                "function": {
                                    "name": block.get("name").and_then(Value::as_str).unwrap_or(""),
                                    "arguments": serde_json::to_string(block.get("input").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".to_string()),
                                },
                            })),
                            _ => {}
                        }
                    }
                    let mut msg = Map::new();
                    msg.insert("role".into(), json!("assistant"));
                    if !reasoning.is_empty() {
                        msg.insert("reasoning_content".into(), json!(reasoning));
                    }
                    if !text.is_empty() {
                        msg.insert("content".into(), json!(text));
                    }
                    if !tool_calls.is_empty() {
                        msg.insert("tool_calls".into(), Value::Array(tool_calls));
                    }
                    messages.push(Value::Object(msg));
                } else {
                    let mut user_texts: Vec<String> = Vec::new();
                    let mut user_parts: Vec<Value> = Vec::new();
                    let mut has_image = false;
                    for block in &blocks {
                        match block.get("type").and_then(Value::as_str) {
                            Some("tool_result") => {
                                let mut content_str = text_of_content(block.get("content").unwrap_or(&Value::Null));
                                if block.get("is_error").and_then(Value::as_bool) == Some(true)
                                    && !content_str.is_empty()
                                    && !content_str.starts_with("Error")
                                    && !content_str.starts_with("[Error]")
                                {
                                    content_str = format!("[Error] {content_str}");
                                }
                                messages.push(json!({
                                    "role": "tool",
                                    "tool_call_id": block.get("tool_use_id").and_then(Value::as_str).unwrap_or(""),
                                    "content": content_str,
                                }));
                            }
                            Some("image") => {
                                let url = if let Some(source) = block.get("source") {
                                    if source.get("type").and_then(Value::as_str) == Some("base64") {
                                        if let Some(data) =
                                            source.get("data").and_then(Value::as_str).filter(|s| !s.is_empty())
                                        {
                                            let media_type = source
                                                .get("media_type")
                                                .and_then(Value::as_str)
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or("image/png");
                                            format!("data:{media_type};base64,{data}")
                                        } else {
                                            String::new()
                                        }
                                    } else {
                                        source.get("url").and_then(Value::as_str).unwrap_or("").to_string()
                                    }
                                } else {
                                    String::new()
                                };
                                if !url.is_empty() {
                                    has_image = true;
                                    user_parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
                                }
                            }
                            Some("text") => {
                                let t = block.get("text").and_then(Value::as_str).unwrap_or("");
                                user_texts.push(t.to_string());
                                user_parts.push(json!({ "type": "text", "text": t }));
                            }
                            _ => {}
                        }
                    }
                    if has_image {
                        messages.push(json!({ "role": "user", "content": user_parts }));
                    } else if !user_texts.is_empty() {
                        messages.push(json!({ "role": "user", "content": user_texts.join("\n") }));
                    }
                }
            }
            _ => {}
        }
    }

    let mut out = Map::new();
    out.insert("model".into(), json!(target_model));
    out.insert("messages".into(), Value::Array(messages));
    if let Some(max_tokens) = body.get("max_tokens") {
        out.insert("max_tokens".into(), max_tokens.clone());
    }
    if let Some(stream) = body.get("stream") {
        out.insert("stream".into(), stream.clone());
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = body.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    if let Some(stop) = body.get("stop_sequences") {
        out.insert("stop".into(), stop.clone());
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let converted: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let name = tool
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                let mut params = tool
                    .get("input_schema")
                    .cloned()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                if let Some(obj) = params.as_object_mut() {
                    obj.entry("type".to_string()).or_insert_with(|| json!("object"));
                    obj.entry("properties".to_string()).or_insert_with(|| json!({}));
                }
                Some(json!({
                    "type": "function",
                    "function": {
                        "name": name,
                        "description": tool.get("description").and_then(Value::as_str).unwrap_or(""),
                        "parameters": params,
                    }
                }))
            })
            .collect();
        if !converted.is_empty() {
            out.insert("tools".into(), Value::Array(converted));
        }
    }
    if let Some(choice) = body.get("tool_choice") {
        if let Some(obj) = choice.as_object() {
            match obj.get("type").and_then(Value::as_str) {
                Some("auto") => {
                    out.insert("tool_choice".into(), json!("auto"));
                }
                Some("any") => {
                    out.insert("tool_choice".into(), json!("required"));
                }
                Some("none") => {
                    out.insert("tool_choice".into(), json!("none"));
                }
                Some("tool") => {
                    if let Some(name) = obj
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        out.insert(
                            "tool_choice".into(),
                            json!({ "type": "function", "function": { "name": name } }),
                        );
                    }
                }
                _ => {}
            }
        } else if choice.is_string() {
            out.insert("tool_choice".into(), choice.clone());
        }
    }
    Value::Object(out)
}

/// OpenAI chat completion response -> Claude Messages response.
pub fn openai_response_to_claude(body: &Value, model: &str) -> Value {
    let msg_id = body.get("id").and_then(Value::as_str).unwrap_or("msg");
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let message = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let mut content: Vec<Value> = Vec::new();
    if let Some(reasoning) = message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        content.push(json!({ "type": "thinking", "thinking": reasoning }));
    }
    if let Some(text) = message.get("content").and_then(Value::as_str)
        && !text.is_empty()
    {
        content.push(json!({ "type": "text", "text": text }));
    }
    if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (idx, call) in tool_calls.iter().enumerate() {
            let function = call.get("function").cloned().unwrap_or_else(|| json!({}));
            let raw_id = call.get("id").and_then(Value::as_str).unwrap_or("");
            content.push(json!({
                "type": "tool_use",
                "id": super::claude_compat::sanitize_tool_use_id(raw_id, msg_id, idx),
                "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                "input": parse_arguments(function.get("arguments").unwrap_or(&Value::Null)),
            }));
        }
    }
    let stop_reason = match choice.get("finish_reason").and_then(Value::as_str) {
        Some("length") => "max_tokens",
        Some("tool_calls") => "tool_use",
        _ => "end_turn",
    };
    let usage = body.get("usage").cloned().unwrap_or_else(|| json!({}));
    let prompt_tokens = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
    let prompt_details = usage.get("prompt_tokens_details").cloned().unwrap_or_else(|| json!({}));
    let cache_read_tokens = prompt_details.get("cached_tokens").and_then(Value::as_i64).unwrap_or(0);
    let cache_creation_tokens = prompt_details
        .get("cache_creation_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let input_tokens = prompt_tokens.saturating_sub(cache_read_tokens + cache_creation_tokens);
    let output_tokens = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);

    json!({
        "id": body.get("id").and_then(Value::as_str).unwrap_or("msg"),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "cache_read_input_tokens": cache_read_tokens,
            "cache_creation_input_tokens": cache_creation_tokens,
        },
    })
}

/// OpenAI Responses API request -> OpenAI chat completions request.
pub fn responses_request_to_openai(body: &Value, target_model: &str) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(instructions) = body.get("instructions").and_then(Value::as_str)
        && !instructions.is_empty()
    {
        messages.push(json!({ "role": "system", "content": instructions }));
    }
    match body.get("input") {
        Some(Value::String(text)) => messages.push(json!({ "role": "user", "content": text })),
        Some(Value::Array(items)) => {
            for item in items {
                let item_type = item.get("type").and_then(Value::as_str);
                match item_type {
                    Some("function_call_output") => messages.push(json!({
                        "role": "tool",
                        "tool_call_id": item.get("call_id").and_then(Value::as_str).unwrap_or(""),
                        "content": item.get("output").and_then(Value::as_str).unwrap_or(""),
                    })),
                    Some("function_call") => messages.push(json!({
                        "role": "assistant",
                        "tool_calls": [{
                            "id": item.get("call_id").and_then(Value::as_str).unwrap_or(""),
                            "type": "function",
                            "function": {
                                "name": item.get("name").and_then(Value::as_str).unwrap_or(""),
                                "arguments": tool_args_string(item.get("arguments")).unwrap_or_else(|| "{}".to_string()),
                            },
                        }],
                    })),
                    _ => {
                        let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                        let content = item.get("content").cloned().unwrap_or(Value::Null);
                        let text = match content {
                            Value::String(s) => s,
                            Value::Array(blocks) => blocks
                                .iter()
                                .filter_map(|block| block.get("text").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(""),
                            _ => String::new(),
                        };
                        messages.push(json!({ "role": role, "content": text }));
                    }
                }
            }
        }
        _ => {}
    }
    let mut out = Map::new();
    out.insert("model".into(), json!(target_model));
    out.insert("messages".into(), Value::Array(messages));
    if let Some(max_tokens) = body.get("max_output_tokens") {
        out.insert("max_tokens".into(), max_tokens.clone());
    }
    if let Some(stream) = body.get("stream") {
        out.insert("stream".into(), stream.clone());
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let converted: Vec<Value> = tools
            .iter()
            .filter(|tool| tool.get("type").and_then(Value::as_str) == Some("function"))
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": tool.get("description").and_then(Value::as_str).unwrap_or(""),
                        "parameters": tool.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                    }
                })
            })
            .collect();
        if !converted.is_empty() {
            out.insert("tools".into(), Value::Array(converted));
        }
    }
    Value::Object(out)
}

/// OpenAI chat completion response -> OpenAI Responses API response.
pub fn openai_response_to_responses(body: &Value, model: &str) -> Value {
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let message = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let text = message.get("content").and_then(Value::as_str).unwrap_or("");
    let mut output: Vec<Value> = Vec::new();
    if !text.is_empty()
        || message
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    {
        output.push(json!({
            "type": "message",
            "id": format!("msg_{}", uuid::Uuid::new_v4().simple()),
            "status": "completed",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": text, "annotations": [] }],
        }));
    }
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (idx, call) in calls.iter().enumerate() {
            let func = call.get("function").cloned().unwrap_or_else(|| json!({}));
            let call_id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{idx}"));
            let args = tool_args_string(func.get("arguments")).unwrap_or_else(|| "{}".to_string());
            output.push(json!({
                "type": "function_call",
                "id": format!("fc_{}", uuid::Uuid::new_v4().simple()),
                "call_id": call_id,
                "name": func.get("name").and_then(Value::as_str).unwrap_or(""),
                "arguments": args,
                "status": "completed",
            }));
        }
    }
    let usage = body.get("usage").cloned().unwrap_or_else(|| json!({}));
    let input_tokens = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
    let output_tokens = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);
    json!({
        "id": format!("resp_{}", uuid::Uuid::new_v4().simple()),
        "object": "response",
        "created_at": chrono::Utc::now().timestamp(),
        "status": "completed",
        "model": model,
        "output": output,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "total_tokens": input_tokens + output_tokens,
        },
    })
}

/// Extract a text delta from one OpenAI SSE `data:` payload (for Claude/Responses clients).
pub fn openai_sse_text_delta(payload: &Value) -> Option<String> {
    payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|choice| choice.get("delta"))
        .and_then(|delta| delta.get("content"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub fn openai_sse_finish_reason(payload: &Value) -> Option<String> {
    payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|choice| choice.get("finish_reason"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Convert a complete OpenAI chat completion response body into SSE frames (used when a
/// streaming client hits a non-streaming upstream or a provider forces non-stream).
pub fn openai_response_as_sse(body: &Value) -> String {
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let message = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let id = body.get("id").and_then(Value::as_str).unwrap_or("chatcmpl");
    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
    let created = body.get("created").and_then(Value::as_i64).unwrap_or(0);
    let mut out = String::new();
    if let Some(text) = message.get("content").and_then(Value::as_str)
        && !text.is_empty()
    {
        let chunk = json!({
            "id": id, "object": "chat.completion.chunk", "created": created, "model": model,
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }],
        });
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array)
        && !calls.is_empty()
    {
        let delta_calls: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(idx, call)| {
                let func = call.get("function").cloned().unwrap_or_else(|| json!({}));
                json!({
                    "index": idx,
                    "id": call.get("id").and_then(Value::as_str).unwrap_or(""),
                    "type": "function",
                    "function": {
                        "name": func.get("name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": tool_args_string(func.get("arguments")).unwrap_or_else(|| "{}".to_string()),
                    }
                })
            })
            .collect();
        let chunk = json!({
            "id": id, "object": "chat.completion.chunk", "created": created, "model": model,
            "choices": [{ "index": 0, "delta": { "role": "assistant", "tool_calls": delta_calls }, "finish_reason": null }],
        });
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    let finish = choice.get("finish_reason").and_then(Value::as_str).unwrap_or_else(|| {
        if message
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            "tool_calls"
        } else {
            "stop"
        }
    });
    let final_chunk = json!({
        "id": id, "object": "chat.completion.chunk", "created": created, "model": model,
        "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }],
        "usage": body.get("usage").cloned().unwrap_or_else(|| json!({})),
    });
    out.push_str(&format!("data: {final_chunk}\n\n"));
    out.push_str("data: [DONE]\n\n");
    out
}

/// Gemini `generateContent` request -> OpenAI chat completions request.
pub fn gemini_request_to_openai(body: &Value, target_model: &str) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(system) = body
        .get("systemInstruction")
        .and_then(|s| s.get("parts"))
        .and_then(Value::as_array)
    {
        let text: String = system
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            messages.push(json!({ "role": "system", "content": text }));
        }
    }
    for content in body.get("contents").and_then(Value::as_array).into_iter().flatten() {
        let role = content.get("role").and_then(Value::as_str).unwrap_or("user");
        let role = if role == "model" { "assistant" } else { "user" };
        let mut text = String::new();
        let mut parts_out: Vec<Value> = Vec::new();
        let mut tool_calls: Vec<Value> = Vec::new();
        for part in content.get("parts").and_then(Value::as_array).into_iter().flatten() {
            if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                text.push_str(chunk);
                parts_out.push(json!({ "type": "text", "text": chunk }));
            }
            if let Some(call) = part.get("functionCall") {
                tool_calls.push(json!({
                    "id": format!("call_{}", uuid::Uuid::new_v4().simple()),
                    "type": "function",
                    "function": {
                        "name": call.get("name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": serde_json::to_string(call.get("args").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".into()),
                    },
                }));
            }
            if let Some(response) = part.get("functionResponse") {
                messages.push(json!({
                    "role": "tool",
                    "name": response.get("name").and_then(Value::as_str).unwrap_or("tool"),
                    "content": serde_json::to_string(response.get("response").unwrap_or(&json!({}))).unwrap_or_else(|_| "{}".into()),
                }));
            }
            if let Some(inline) = part.get("inlineData") {
                let mime = inline.get("mimeType").and_then(Value::as_str).unwrap_or("image/png");
                let data = inline.get("data").and_then(Value::as_str).unwrap_or("");
                parts_out
                    .push(json!({ "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{data}") } }));
            }
            if let Some(file) = part.get("fileData") {
                let uri = file.get("fileUri").and_then(Value::as_str).unwrap_or("");
                parts_out.push(json!({ "type": "image_url", "image_url": { "url": uri } }));
            }
        }
        if role == "assistant" {
            let mut message = Map::new();
            message.insert("role".into(), json!("assistant"));
            message.insert(
                "content".into(),
                if text.is_empty() { Value::Null } else { json!(text) },
            );
            if !tool_calls.is_empty() {
                message.insert("tool_calls".into(), Value::Array(tool_calls));
            }
            messages.push(Value::Object(message));
        } else if !parts_out.is_empty() {
            let has_image = parts_out
                .iter()
                .any(|p| p.get("type").and_then(Value::as_str) == Some("image_url"));
            if has_image {
                messages.push(json!({ "role": "user", "content": parts_out }));
            } else {
                messages.push(json!({ "role": "user", "content": text }));
            }
        }
    }

    let mut out = Map::new();
    out.insert("model".into(), json!(target_model));
    out.insert("messages".into(), Value::Array(messages));
    if let Some(config) = body.get("generationConfig") {
        for (source, target) in [
            ("temperature", "temperature"),
            ("topP", "top_p"),
            ("topK", "top_k"),
            ("maxOutputTokens", "max_tokens"),
            ("candidateCount", "n"),
        ] {
            if let Some(value) = config.get(source) {
                out.insert(target.into(), value.clone());
            }
        }
        if let Some(stop) = config.get("stopSequences") {
            out.insert("stop".into(), stop.clone());
        }
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        let mut functions = Vec::new();
        for tool in tools {
            for decl in tool
                .get("functionDeclarations")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                functions.push(json!({
                    "type": "function",
                    "function": {
                        "name": decl.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": decl.get("description").and_then(Value::as_str).unwrap_or(""),
                        "parameters": decl.get("parameters").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                    },
                }));
            }
        }
        if !functions.is_empty() {
            out.insert("tools".into(), Value::Array(functions));
        }
    }
    Value::Object(out)
}

/// OpenAI chat completion response -> Gemini `generateContent` response.
pub fn openai_response_to_gemini(body: &Value, model: &str) -> Value {
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let message = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let mut parts: Vec<Value> = Vec::new();
    if let Some(text) = message.get("content").and_then(Value::as_str)
        && !text.is_empty()
    {
        parts.push(json!({ "text": text }));
    }
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let function = call.get("function").cloned().unwrap_or_else(|| json!({}));
            parts.push(json!({
                "functionCall": {
                    "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                    "args": parse_arguments(function.get("arguments").unwrap_or(&Value::Null)),
                }
            }));
        }
    }
    let finish = match choice.get("finish_reason").and_then(Value::as_str) {
        Some("length") => "MAX_TOKENS",
        Some("content_filter") => "SAFETY",
        _ => "STOP",
    };
    let usage = body.get("usage").cloned().unwrap_or_else(|| json!({}));
    let prompt = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
    let completion = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);
    json!({
        "candidates": [{
            "content": { "role": "model", "parts": parts },
            "finishReason": finish,
            "index": 0,
        }],
        "usageMetadata": {
            "promptTokenCount": prompt,
            "candidatesTokenCount": completion,
            "totalTokenCount": prompt + completion,
        },
        "modelVersion": model,
    })
}

/// Convert one OpenAI SSE `data:` frame into a Gemini `streamGenerateContent` frame.
pub fn openai_sse_frame_to_gemini(frame: &str) -> Option<String> {
    let data = frame.trim().strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return None;
    }
    let payload: Value = serde_json::from_str(data).ok()?;
    let delta = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|choice| choice.get("delta"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let finish = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|choice| choice.get("finish_reason"))
        .and_then(Value::as_str);
    let text = delta.get("content").and_then(Value::as_str).unwrap_or("");
    let has_usage = payload.get("usage").and_then(Value::as_object).is_some();
    if text.is_empty() && finish.is_none() && !has_usage {
        return None;
    }
    let mut parts: Vec<Value> = Vec::new();
    if !text.is_empty() {
        parts.push(json!({ "text": text }));
    }
    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let function = call.get("function").cloned().unwrap_or_else(|| json!({}));
            parts.push(json!({
                "functionCall": {
                    "name": function.get("name").and_then(Value::as_str).unwrap_or(""),
                    "args": parse_arguments(function.get("arguments").unwrap_or(&Value::Null)),
                }
            }));
        }
    }
    let mut candidate = json!({ "content": { "role": "model", "parts": parts }, "index": 0 });
    if let Some(reason) = finish {
        candidate["finishReason"] = json!(match reason {
            "length" => "MAX_TOKENS",
            "content_filter" => "SAFETY",
            _ => "STOP",
        });
    }
    let mut out = json!({ "candidates": [candidate] });
    if let Some(usage) = payload.get("usage") {
        let prompt = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
        let completion = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);
        out["usageMetadata"] = json!({
            "promptTokenCount": prompt,
            "candidatesTokenCount": completion,
            "totalTokenCount": prompt + completion,
        });
    }
    Some(format!("data: {out}\n\n"))
}

/// Gemini-compatible model list derived from the OpenAI model list.
pub fn openai_models_to_gemini(data: &[Value]) -> Vec<Value> {
    data.iter()
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?;
            Some(json!({
                "name": format!("models/{id}"),
                "displayName": model.get("name").and_then(Value::as_str).unwrap_or(id),
                "supportedGenerationMethods": ["generateContent", "streamGenerateContent", "countTokens"],
            }))
        })
        .collect()
}

const RESPONSES_API_ALLOWLIST: &[&str] = &[
    "model",
    "input",
    "instructions",
    "tools",
    "tool_choice",
    "stream",
    "store",
    "reasoning",
    "service_tier",
    "include",
    "prompt_cache_key",
    "client_metadata",
    "text",
    "parallel_tool_calls",
];

const CODEX_DEFAULT_INSTRUCTIONS: &str =
    "You are Codex, based on GPT-5. You are running as a coding agent in the Codex CLI on a user's computer.";

const ANTIGRAVITY_DEFAULT_SYSTEM: &str = "You are Antigravity Agent, a powerful agentic AI coding assistant designed by the Google engineering team.\n\
You are pair programming with a USER to solve their coding task. The task may require creating a new codebase, modifying or debugging an existing codebase, or simply answering a question.\n\
The USER will send you requests, which you must always prioritize addressing. User requests are enclosed within <USER_REQUEST> tags.";

/// OpenAI Chat Completions request -> OpenAI Responses API request (used by `codex` / `openai-responses`).
pub fn openai_to_responses_request(body: &Value, target_model: &str, is_codex: bool) -> Value {
    let mut out = if body.get("input").is_some() {
        let mut cloned = body.clone();
        if let Some(map) = cloned.as_object_mut() {
            map.insert("model".into(), json!(target_model));
            map.insert("stream".into(), json!(true));
            map.insert("store".into(), json!(false));
            map.remove("max_tokens");
            map.remove("max_completion_tokens");
        }
        cloned
    } else {
        let mut input: Vec<Value> = Vec::new();
        let mut instructions = String::new();
        let mut has_instructions = false;

        for msg in body
            .get("messages")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
            match role {
                "system" | "developer" => {
                    let text = text_of_content(msg.get("content").unwrap_or(&Value::Null));
                    if !has_instructions {
                        instructions = text;
                        has_instructions = true;
                    } else if !text.is_empty() {
                        input.push(json!({
                            "type": "message",
                            "role": "developer",
                            "content": [{ "type": "input_text", "text": text }],
                        }));
                    }
                }
                "user" | "assistant" => {
                    let content_type = if role == "user" { "input_text" } else { "output_text" };
                    let content: Vec<Value> = match msg.get("content") {
                        Some(Value::String(text)) => {
                            if text.is_empty() {
                                Vec::new()
                            } else {
                                vec![json!({ "type": content_type, "text": text })]
                            }
                        }
                        Some(Value::Array(blocks)) => blocks
                            .iter()
                            .filter_map(|c| {
                                let kind = c.get("type").and_then(Value::as_str).unwrap_or("");
                                if kind == "text" || kind == "input_text" || kind == "output_text" {
                                    Some(json!({
                                        "type": content_type,
                                        "text": c.get("text").and_then(Value::as_str).unwrap_or(""),
                                    }))
                                } else if kind == "image_url" {
                                    let url = c
                                        .get("image_url")
                                        .and_then(|v| v.as_str().or_else(|| v.get("url").and_then(Value::as_str)))
                                        .unwrap_or("");
                                    let detail = c
                                        .get("image_url")
                                        .and_then(|v| v.get("detail"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("auto");
                                    Some(json!({
                                        "type": "input_image",
                                        "image_url": url,
                                        "detail": detail,
                                    }))
                                } else if kind == "input_image" {
                                    Some(c.clone())
                                } else {
                                    None
                                }
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    if !content.is_empty() {
                        input.push(json!({
                            "type": "message",
                            "role": role,
                            "content": content,
                        }));
                    }
                    if role == "assistant"
                        && let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array)
                    {
                        for tc in tool_calls {
                            let func = tc.get("function");
                            let name = func.and_then(|f| f.get("name")).and_then(Value::as_str).unwrap_or("");
                            if name.trim().is_empty() {
                                continue;
                            }
                            let args = match func.and_then(|f| f.get("arguments")) {
                                Some(Value::String(s)) => s.clone(),
                                Some(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string()),
                                None => "{}".to_string(),
                            };
                            input.push(json!({
                                "type": "function_call",
                                "call_id": tc.get("id").and_then(Value::as_str).unwrap_or("call_0"),
                                "name": name,
                                "arguments": args,
                            }));
                        }
                    }
                }
                "tool" => {
                    let output = text_of_content(msg.get("content").unwrap_or(&Value::Null));
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": msg.get("tool_call_id").and_then(Value::as_str).unwrap_or("call_0"),
                        "output": output,
                    }));
                }
                _ => {}
            }
        }

        if is_codex && instructions.trim().is_empty() {
            instructions = CODEX_DEFAULT_INSTRUCTIONS.to_string();
        }

        let mut map = Map::new();
        map.insert("model".into(), json!(target_model));
        map.insert("input".into(), Value::Array(input));
        map.insert("stream".into(), json!(true));
        map.insert("store".into(), json!(false));
        if !instructions.is_empty() || is_codex {
            map.insert("instructions".into(), json!(instructions));
        }

        if let Some(tools) = body.get("tools").and_then(Value::as_array) {
            let flat: Vec<Value> = tools
                .iter()
                .filter_map(|tool| {
                    if tool.get("type").and_then(Value::as_str) == Some("function")
                        && let Some(func) = tool.get("function")
                    {
                        let name = func.get("name").and_then(Value::as_str)?.trim();
                        if name.is_empty() {
                            return None;
                        }
                        let mut params = func
                            .get("parameters")
                            .cloned()
                            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                        if let Some(pm) = params.as_object_mut()
                            && pm.get("type").and_then(Value::as_str) == Some("object")
                            && !pm.contains_key("properties")
                        {
                            pm.insert("properties".into(), json!({}));
                        }
                        let mut item = json!({
                            "type": "function",
                            "name": name,
                            "description": func.get("description").and_then(Value::as_str).unwrap_or(""),
                            "parameters": params,
                        });
                        if let Some(strict) = func.get("strict") {
                            item["strict"] = strict.clone();
                        }
                        Some(item)
                    } else {
                        Some(tool.clone())
                    }
                })
                .collect();
            if !flat.is_empty() {
                map.insert("tools".into(), Value::Array(flat));
            }
        }
        if let Some(tc) = body.get("tool_choice") {
            map.insert("tool_choice".into(), tc.clone());
        }
        if let Some(reasoning) = body.get("reasoning") {
            map.insert("reasoning".into(), reasoning.clone());
        } else if let Some(effort) = body.get("reasoning_effort").and_then(Value::as_str) {
            let lower = effort.trim().to_ascii_lowercase();
            let normalized = match lower.as_str() {
                "" | "none" | "off" => None,
                "minimal" | "low" => Some("low"),
                "medium" => Some("medium"),
                "high" => Some("high"),
                "xhigh" | "max" | "ultra" => Some("xhigh"),
                other => Some(other),
            };
            if let Some(eff) = normalized {
                map.insert("reasoning".into(), json!({ "effort": eff, "summary": "auto" }));
            }
        }
        if let Some(rf) = body.get("response_format") {
            match rf.get("type").and_then(Value::as_str) {
                Some("json_object") => {
                    map.insert("text".into(), json!({ "format": { "type": "json_object" } }));
                }
                Some("json_schema") => {
                    if let Some(schema_obj) = rf.get("json_schema") {
                        map.insert(
                            "text".into(),
                            json!({
                                "format": {
                                    "type": "json_schema",
                                    "name": schema_obj.get("name").and_then(Value::as_str).unwrap_or("response"),
                                    "schema": schema_obj.get("schema").cloned().unwrap_or_else(|| json!({})),
                                    "strict": schema_obj.get("strict").cloned().unwrap_or(json!(true)),
                                }
                            }),
                        );
                    }
                }
                _ => {}
            }
        }
        if !is_codex {
            if let Some(temp) = body.get("temperature") {
                map.insert("temperature".into(), temp.clone());
            }
            if let Some(top_p) = body.get("top_p") {
                map.insert("top_p".into(), top_p.clone());
            }
            if let Some(max_out) = body
                .get("max_output_tokens")
                .or_else(|| body.get("max_completion_tokens"))
                .or_else(|| body.get("max_tokens"))
            {
                map.insert("max_output_tokens".into(), max_out.clone());
            }
        }
        if let Some(st) = body.get("service_tier") {
            map.insert("service_tier".into(), st.clone());
        }
        Value::Object(map)
    };

    if is_codex && let Some(map) = out.as_object_mut() {
        map.retain(|k, _| RESPONSES_API_ALLOWLIST.contains(&k.as_str()));
    }
    out
}

/// Convert a non-streaming OpenAI Responses API JSON object into OpenAI chat completion format.
pub fn responses_json_to_openai_response(body: &Value, model: &str) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    for item in body
        .get("output")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                for part in item
                    .get("content")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                {
                    if let Some(t) = part.get("text").and_then(Value::as_str) {
                        text.push_str(t);
                    }
                }
            }
            Some("reasoning") => {
                for s in item
                    .get("summary")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                {
                    if let Some(t) = s.get("text").and_then(Value::as_str) {
                        reasoning.push_str(t);
                    }
                }
            }
            Some("function_call") => {
                tool_calls.push(json!({
                    "id": item.get("call_id").or_else(|| item.get("id")).and_then(Value::as_str).unwrap_or("call_0"),
                    "type": "function",
                    "function": {
                        "name": item.get("name").and_then(Value::as_str).unwrap_or(""),
                        "arguments": tool_args_string(item.get("arguments")).unwrap_or_else(|| "{}".to_string()),
                    }
                }));
            }
            _ => {}
        }
    }
    let usage = body.get("usage").cloned().unwrap_or_else(|| json!({}));
    let prompt_tokens = usage.get("input_tokens").and_then(Value::as_i64).unwrap_or(0);
    let completion_tokens = usage.get("output_tokens").and_then(Value::as_i64).unwrap_or(0);
    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    if text.is_empty() && !tool_calls.is_empty() {
        message.insert("content".into(), Value::Null);
    } else {
        message.insert("content".into(), json!(text));
    }
    if !reasoning.is_empty() {
        message.insert("reasoning_content".into(), json!(reasoning));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".into(), Value::Array(tool_calls.clone()));
    }
    let finish_reason = if !tool_calls.is_empty() { "tool_calls" } else { "stop" };
    json!({
        "id": format!("chatcmpl-{}", body.get("id").and_then(Value::as_str).unwrap_or("resp")),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason,
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens,
        },
    })
}

#[derive(Default)]
pub struct ResponsesStreamState {
    pub tool_indices: std::collections::HashMap<String, usize>,
    pub output_tool_indices: std::collections::HashMap<usize, usize>,
    pub args_emitted: std::collections::HashSet<usize>,
    pub next_tool_index: usize,
    pub finish_sent: bool,
    pub saw_tool_call: bool,
}

fn tool_args_string(val: Option<&Value>) -> Option<String> {
    match val {
        Some(Value::String(s)) => Some(s.clone()),
        Some(v @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string(v).ok(),
        _ => None,
    }
}

fn lookup_responses_tool_index(payload: &Value, item: Option<&Value>, state: &ResponsesStreamState) -> usize {
    item.and_then(|i| i.get("id").and_then(Value::as_str))
        .or_else(|| payload.get("item_id").and_then(Value::as_str))
        .and_then(|id| state.tool_indices.get(id).copied())
        .or_else(|| {
            payload
                .get("output_index")
                .and_then(Value::as_u64)
                .and_then(|oi| state.output_tool_indices.get(&(oi as usize)).copied())
        })
        .unwrap_or_else(|| state.next_tool_index.saturating_sub(1))
}

/// Convert one OpenAI Responses API SSE `data:` JSON payload into an OpenAI chunk `Value`.
pub fn responses_sse_payload_to_openai_chunk(
    payload: &Value,
    model: &str,
    state: &mut ResponsesStreamState,
) -> Result<Option<Value>, String> {
    let event_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    match event_type {
        "response.output_text.delta" => {
            let delta = payload.get("delta").and_then(Value::as_str).unwrap_or("");
            if delta.is_empty() {
                return Ok(None);
            }
            Ok(Some(json!({
                "model": model,
                "choices": [{ "index": 0, "delta": { "content": delta }, "finish_reason": null }],
            })))
        }
        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
            let delta = payload.get("delta").and_then(Value::as_str).unwrap_or("");
            if delta.is_empty() {
                return Ok(None);
            }
            Ok(Some(json!({
                "model": model,
                "choices": [{ "index": 0, "delta": { "reasoning_content": delta }, "finish_reason": null }],
            })))
        }
        "response.output_item.added" => {
            let Some(item) = payload.get("item") else {
                return Ok(None);
            };
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type != "function_call" && item_type != "custom_tool_call" {
                return Ok(None);
            }
            let idx = state.next_tool_index;
            state.next_tool_index += 1;
            state.saw_tool_call = true;
            if let Some(item_id) = item.get("id").and_then(Value::as_str) {
                state.tool_indices.insert(item_id.to_string(), idx);
            }
            if let Some(output_index) = payload.get("output_index").and_then(Value::as_u64) {
                state.output_tool_indices.insert(output_index as usize, idx);
            }
            let call_id = item
                .get("call_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("call_0");
            let name = item.get("name").and_then(Value::as_str).unwrap_or("");
            Ok(Some(json!({
                "model": model,
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": idx,
                            "id": call_id,
                            "type": "function",
                            "function": { "name": name, "arguments": "" }
                        }]
                    },
                    "finish_reason": null,
                }],
            })))
        }
        "response.function_call_arguments.delta" | "response.custom_tool_call_input.delta" => {
            let Some(delta) = tool_args_string(payload.get("delta")).filter(|s| !s.is_empty()) else {
                return Ok(None);
            };
            let idx = lookup_responses_tool_index(payload, None, state);
            state.args_emitted.insert(idx);
            Ok(Some(json!({
                "model": model,
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{ "index": idx, "function": { "arguments": delta } }]
                    },
                    "finish_reason": null,
                }],
            })))
        }
        "response.function_call_arguments.done" => {
            let idx = lookup_responses_tool_index(payload, None, state);
            if let Some(full_args) = tool_args_string(payload.get("arguments")).filter(|s| !s.is_empty())
                && !state.args_emitted.contains(&idx)
            {
                state.args_emitted.insert(idx);
                return Ok(Some(json!({
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{ "index": idx, "function": { "arguments": full_args } }]
                        },
                        "finish_reason": null,
                    }],
                })));
            }
            Ok(None)
        }
        "response.output_item.done" => {
            let Some(item) = payload.get("item") else {
                return Ok(None);
            };
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type != "function_call" && item_type != "custom_tool_call" {
                return Ok(None);
            }
            let idx = lookup_responses_tool_index(payload, Some(item), state);
            if let Some(full_args) = tool_args_string(item.get("arguments")).filter(|s| !s.is_empty())
                && !state.args_emitted.contains(&idx)
            {
                state.args_emitted.insert(idx);
                return Ok(Some(json!({
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "delta": {
                            "tool_calls": [{ "index": idx, "function": { "arguments": full_args } }]
                        },
                        "finish_reason": null,
                    }],
                })));
            }
            Ok(None)
        }
        "response.completed" | "response.done" => {
            if state.finish_sent {
                return Ok(None);
            }
            state.finish_sent = true;
            let finish = if state.saw_tool_call { "tool_calls" } else { "stop" };
            let mut chunk = json!({
                "model": model,
                "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }],
            });
            if let Some(u) = payload.get("response").and_then(|r| r.get("usage")) {
                let prompt = u
                    .get("input_tokens")
                    .or_else(|| u.get("prompt_tokens"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let completion = u
                    .get("output_tokens")
                    .or_else(|| u.get("completion_tokens"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                chunk["usage"] = json!({
                    "prompt_tokens": prompt,
                    "completion_tokens": completion,
                    "total_tokens": prompt + completion,
                });
            }
            Ok(Some(chunk))
        }
        "error" | "response.failed" => {
            let err_msg = payload
                .get("error")
                .or_else(|| payload.get("response").and_then(|r| r.get("error")))
                .and_then(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str()))
                .unwrap_or("Responses API stream error");
            Err(err_msg.to_string())
        }
        _ => Ok(None),
    }
}

/// Collect an OpenAI SSE or Responses API SSE stream into a single non-streaming OpenAI chat completion.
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

pub fn collect_openai_sse_to_response(raw_bytes: &[u8], model: &str, is_responses_sse: bool) -> Result<Value, String> {
    let text = String::from_utf8_lossy(raw_bytes);
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut finish_reason: Option<String> = None;
    let mut saw_done = false;
    let mut prompt_tokens = 0i64;
    let mut completion_tokens = 0i64;
    let mut cached_tokens = 0i64;
    let mut tools: Vec<(String, String, String)> = Vec::new();
    let mut resp_state = ResponsesStreamState::default();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        let data = rest.trim();
        if data.is_empty() {
            continue;
        }
        if data == "[DONE]" {
            saw_done = true;
            continue;
        }
        let Ok(payload) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if is_responses_sse
            && matches!(
                payload.get("type").and_then(Value::as_str),
                Some("response.completed" | "response.incomplete")
            )
        {
            saw_done = true;
        }
        if let Some(err) = payload.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| err.as_str())
                .unwrap_or("Upstream SSE error");
            return Err(msg.to_string());
        }
        let raw_usage = if is_responses_sse {
            payload.get("response").and_then(|response| response.get("usage"))
        } else {
            payload.get("usage")
        };
        if let Some(usage) = raw_usage {
            cached_tokens = cached_tokens.max(cached_tokens_from_usage(usage));
        }
        let chunk = if is_responses_sse {
            match responses_sse_payload_to_openai_chunk(&payload, model, &mut resp_state)? {
                Some(c) => c,
                None => continue,
            }
        } else {
            payload
        };

        if let Some(u) = chunk.get("usage") {
            if let Some(p) = u.get("prompt_tokens").and_then(Value::as_i64) {
                prompt_tokens = p;
            }
            if let Some(c) = u.get("completion_tokens").and_then(Value::as_i64) {
                completion_tokens = c;
            }
        }
        if let Some(choice) = chunk.get("choices").and_then(Value::as_array).and_then(|a| a.first()) {
            if let Some(fr) = choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                finish_reason = Some(fr.to_string());
            }
            if let Some(delta) = choice.get("delta") {
                if let Some(c) = delta.get("content").and_then(Value::as_str) {
                    content.push_str(c);
                }
                if let Some(r) = delta.get("reasoning_content").and_then(Value::as_str) {
                    reasoning.push_str(r);
                } else if let Some(r) = delta.get("reasoning").and_then(Value::as_str) {
                    reasoning.push_str(r);
                }
                if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        let tc_id = tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());
                        let tc_name = tc
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty());
                        let idx = if let Some(explicit) = tc.get("index").and_then(Value::as_u64) {
                            explicit as usize
                        } else if let Some(id) = tc_id
                            && let Some(pos) = tools.iter().position(|(eid, _, _)| eid == id)
                        {
                            pos
                        } else if (tc_id.is_some() || tc_name.is_some())
                            && tools
                                .last()
                                .is_some_and(|(eid, ename, _)| !eid.is_empty() || !ename.is_empty())
                        {
                            tools.len()
                        } else {
                            tools.len().saturating_sub(1)
                        };
                        while tools.len() <= idx {
                            tools.push((String::new(), String::new(), String::new()));
                        }
                        if let Some(id) = tc_id {
                            tools[idx].0 = id.to_string();
                        }
                        if let Some(func) = tc.get("function") {
                            if let Some(name) = tc_name {
                                tools[idx].1 = name.to_string();
                            }
                            if let Some(args) = tool_args_string(func.get("arguments")) {
                                tools[idx].2.push_str(&args);
                            }
                        }
                    }
                }
            }
        }
    }

    if finish_reason.is_none() && !saw_done {
        return Err("Upstream SSE stream ended unexpectedly without finish_reason or [DONE]".to_string());
    }

    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    if content.is_empty() && !tools.is_empty() {
        message.insert("content".into(), Value::Null);
    } else {
        message.insert("content".into(), json!(content));
    }
    if !reasoning.is_empty() {
        message.insert("reasoning_content".into(), json!(reasoning));
    }
    if !tools.is_empty() {
        let calls: Vec<Value> = tools
            .into_iter()
            .enumerate()
            .filter(|(_, (id, name, args))| !id.is_empty() || !name.is_empty() || !args.is_empty())
            .map(|(i, (id, name, args))| {
                json!({
                    "id": if id.is_empty() { format!("call_{i}") } else { id },
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": if args.is_empty() { "{}" } else { &args },
                    }
                })
            })
            .collect();
        if !calls.is_empty() {
            message.insert("tool_calls".into(), Value::Array(calls));
        }
    }
    let fr = finish_reason.unwrap_or_else(|| {
        if message.contains_key("tool_calls") {
            "tool_calls".to_string()
        } else {
            "stop".to_string()
        }
    });
    Ok(json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": fr,
        }],
        "usage": {
            "prompt_tokens": prompt_tokens.max(cached_tokens),
            "prompt_tokens_details": { "cached_tokens": cached_tokens },
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens.max(cached_tokens) + completion_tokens,
        },
    }))
}

/// OpenAI Chat Completions request -> Antigravity Cloud Code `v1internal` envelope.
pub fn openai_to_antigravity_request(body: &Value, target_model: &str, connection: Option<&Value>) -> Value {
    let mut gemini = openai_to_gemini_request(body);
    let mut parts = gemini
        .get("systemInstruction")
        .and_then(|s| s.get("parts"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_ag = parts.iter().any(|p| {
        p.get("text")
            .and_then(Value::as_str)
            .is_some_and(|t| t.contains("You are Antigravity"))
    });
    if !has_ag {
        parts.insert(0, json!({ "text": ANTIGRAVITY_DEFAULT_SYSTEM }));
    }
    gemini["systemInstruction"] = json!({ "role": "user", "parts": parts });

    let session_seed = connection
        .and_then(|c| c.get("id").or_else(|| c.get("email")).and_then(Value::as_str))
        .unwrap_or("anonymous");
    let project = connection
        .and_then(|c| {
            c.get("projectId").and_then(Value::as_str).or_else(|| {
                c.get("providerSpecificData")
                    .and_then(|d| d.get("projectId"))
                    .and_then(Value::as_str)
            })
        })
        .unwrap_or("rising-fact-p41fc");
    let content_count = gemini.get("contents").and_then(Value::as_array).map_or(1, Vec::len);
    let step = (content_count * 2).saturating_sub(1).max(1);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let request_id = format!(
        "agent/{}/{now_ms}/{}/{step}",
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4()
    );
    gemini["sessionId"] = json!(format!("ag-{session_seed}"));

    json!({
        "project": project,
        "model": target_model,
        "userAgent": "antigravity",
        "requestId": request_id,
        "request": gemini,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_to_responses_codex_allowlist_and_tools() {
        let body = json!({
            "messages": [
                { "role": "user", "content": "Hello" }
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "search",
                    "description": "Search",
                    "parameters": { "type": "object" }
                }
            }],
            "temperature": 0.5,
            "response_format": { "type": "json_object" }
        });
        let req = openai_to_responses_request(&body, "gpt-6-luna", true);
        assert_eq!(req["model"], "gpt-6-luna");
        assert_eq!(req["stream"], true);
        assert_eq!(req["store"], false);
        assert!(req.get("temperature").is_none());
        assert!(req["instructions"].as_str().unwrap().contains("Codex"));
        assert_eq!(req["tools"][0]["name"], "search");
        assert!(req["tools"][0]["parameters"].get("properties").is_some());
        assert_eq!(req["text"]["format"]["type"], "json_object");
    }

    #[test]
    fn collect_responses_sse_stream() {
        let raw = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hi \"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"there\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n",
        );
        let resp = collect_openai_sse_to_response(raw.as_bytes(), "cx/gpt-6-luna", true).unwrap();
        assert_eq!(resp["choices"][0]["message"]["content"], "Hi there");
        assert_eq!(resp["choices"][0]["finish_reason"], "stop");
        assert_eq!(resp["usage"]["prompt_tokens"], 5);
        assert_eq!(resp["usage"]["completion_tokens"], 2);
    }

    #[test]
    fn collect_openai_sse_stream() {
        let raw = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}\n\n",
            "data: [DONE]\n\n",
        );
        let resp = collect_openai_sse_to_response(raw.as_bytes(), "cbai/deepseek-v4.1-flash", false).unwrap();
        assert_eq!(resp["choices"][0]["message"]["content"], "OK");
        assert_eq!(resp["usage"]["total_tokens"], 4);
    }

    #[test]
    fn collect_openai_sse_rejects_early_eof_without_finish_reason_or_done() {
        let raw = "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking...\"},\"finish_reason\":null}]}\n\n";
        let err = collect_openai_sse_to_response(raw.as_bytes(), "cbai/deepseek-v4.1-flash", false).unwrap_err();
        assert!(err.contains("without finish_reason or [DONE]"), "{err}");
    }

    #[test]
    fn collect_responses_sse_rejects_early_eof_without_completed() {
        let raw = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n";
        let err = collect_openai_sse_to_response(raw.as_bytes(), "cx/gpt-6-luna", true).unwrap_err();
        assert!(err.contains("without finish_reason or [DONE]"), "{err}");
    }

    #[test]
    fn openai_to_antigravity_envelope_omits_request_type() {
        let body = json!({
            "messages": [{ "role": "user", "content": "Ping" }]
        });
        let conn = json!({ "id": "acc1", "projectId": "proj-123" });
        let env = openai_to_antigravity_request(&body, "gemini-2.5-flash", Some(&conn));
        assert_eq!(env["project"], "proj-123");
        assert_eq!(env["userAgent"], "antigravity");
        assert!(env.get("requestType").is_none());
        assert!(
            env["request"]["systemInstruction"]["parts"][0]["text"]
                .as_str()
                .unwrap()
                .contains("You are Antigravity")
        );
    }

    #[test]
    fn collect_openai_sse_separates_tool_calls_without_index_and_handles_object_args() {
        let raw = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"skill_manage\",\"arguments\":\"{\\\"operations\\\":[{\\\"action\\\":\\\"patch\\\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"}]}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":{\"path\":\"SKILL.md\"}}}]}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        let resp = collect_openai_sse_to_response(raw.as_bytes(), "oc/big-pickle", false).unwrap();
        let calls = resp["choices"][0]["message"]["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["id"], "call_a");
        let args0: Value = serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args0["operations"][0]["action"], "patch");
        assert_eq!(calls[1]["id"], "call_b");
        let args1: Value = serde_json::from_str(calls[1]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args1["path"], "SKILL.md");
    }

    #[test]
    fn collect_responses_sse_handles_arguments_done_and_output_index() {
        let raw = concat!(
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"skill_manage\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"output_index\":0,\"arguments\":\"{\\\"operations\\\":[{\\\"action\\\":\\\"patch\\\"}]}\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
        );
        let resp = collect_openai_sse_to_response(raw.as_bytes(), "oc/muse-ember-1.1-free", true).unwrap();
        let calls = resp["choices"][0]["message"]["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["function"]["name"], "skill_manage");
        let args: Value = serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args["operations"][0]["action"], "patch");
    }

    #[test]
    fn openai_response_to_responses_and_sse_include_tool_calls() {
        let body = json!({
            "id": "chatcmpl-1",
            "model": "oc/big-pickle",
            "created": 1,
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "skill_manage",
                            "arguments": { "operations": [{ "action": "patch" }] }
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8 }
        });
        let resp = openai_response_to_responses(&body, "oc/big-pickle");
        assert_eq!(resp["output"][0]["type"], "function_call");
        assert_eq!(resp["output"][0]["call_id"], "call_1");
        assert_eq!(resp["output"][0]["name"], "skill_manage");
        let parsed: Value = serde_json::from_str(resp["output"][0]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["operations"][0]["action"], "patch");

        let sse = openai_response_as_sse(&body);
        assert!(sse.contains("\"tool_calls\""), "{sse}");
        assert!(sse.contains("\"finish_reason\":\"tool_calls\""), "{sse}");
        assert!(sse.contains("skill_manage"), "{sse}");
    }

    #[test]
    fn claude_request_to_openai_handles_thinking_images_tool_results_and_tool_choice() {
        let req = json!({
            "model": "claude-opus-5",
            "max_tokens": 100,
            "tool_choice": { "type": "any" },
            "tools": [
                { "name": "", "input_schema": { "type": "object" } },
                { "name": "Read", "description": "Read file", "input_schema": {} }
            ],
            "messages": [
                {
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "thinking": "Plan first." },
                        { "type": "text", "text": "Checking file." },
                        { "type": "tool_use", "id": "tu_1", "name": "Read", "input": { "file_path": "a.txt" } }
                    ]
                },
                {
                    "role": "user",
                    "content": [
                        { "type": "tool_result", "tool_use_id": "tu_1", "is_error": true, "content": "not found" },
                        { "type": "text", "text": "Look at this" },
                        { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": "QUJD" } }
                    ]
                }
            ]
        });
        let out = claude_request_to_openai(&req, "oc/model");
        assert_eq!(out["tool_choice"], "required");
        assert_eq!(out["tools"].as_array().unwrap().len(), 1);
        assert_eq!(out["tools"][0]["function"]["name"], "Read");
        assert_eq!(out["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(out["messages"][0]["reasoning_content"], "Plan first.");
        assert_eq!(out["messages"][0]["content"], "Checking file.");
        assert_eq!(out["messages"][1]["role"], "tool");
        assert_eq!(out["messages"][1]["content"], "[Error] not found");
        assert_eq!(out["messages"][2]["role"], "user");
        assert_eq!(out["messages"][2]["content"][0]["type"], "text");
        assert_eq!(
            out["messages"][2]["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,QUJD"
        );
    }

    #[test]
    fn openai_response_to_claude_includes_thinking_and_sanitizes_tool_id() {
        let resp = openai_response_to_claude(
            &json!({
                "id": "chatcmpl:1",
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "reasoning_content": "Hmm",
                        "content": "Done",
                        "tool_calls": [{
                            "id": "call:1/a",
                            "function": { "name": "Bash", "arguments": "{\"command\":\"ls\"}" }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            }),
            "claude-opus-5",
        );
        assert_eq!(resp["content"][0]["type"], "thinking");
        assert_eq!(resp["content"][0]["thinking"], "Hmm");
        assert_eq!(resp["content"][1]["type"], "text");
        assert_eq!(resp["content"][2]["type"], "tool_use");
        assert_eq!(resp["content"][2]["id"], "call_1_a");
        assert_eq!(resp["stop_reason"], "tool_use");
    }
}
