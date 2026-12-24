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
    let input_tokens = body
        .get("usage")
        .and_then(|u| u.get("input_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let output_tokens = body
        .get("usage")
        .and_then(|u| u.get("output_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(0);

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
    let prompt_tokens = usage.get("promptTokenCount").and_then(Value::as_i64).unwrap_or(0);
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
                    let mut tool_calls = Vec::new();
                    for block in &blocks {
                        match block.get("type").and_then(Value::as_str) {
                            Some("text") => text.push_str(block.get("text").and_then(Value::as_str).unwrap_or("")),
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
                    if !text.is_empty() {
                        msg.insert("content".into(), json!(text));
                    }
                    if !tool_calls.is_empty() {
                        msg.insert("tool_calls".into(), Value::Array(tool_calls));
                    }
                    messages.push(Value::Object(msg));
                } else {
                    for block in &blocks {
                        match block.get("type").and_then(Value::as_str) {
                            Some("tool_result") => {
                                messages.push(json!({
                                    "role": "tool",
                                    "tool_call_id": block.get("tool_use_id").and_then(Value::as_str).unwrap_or(""),
                                    "content": text_of_content(block.get("content").unwrap_or(&Value::Null)),
                                }));
                            }
                            Some("image") => {
                                let url = block
                                    .get("source")
                                    .and_then(|s| s.get("url"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                messages.push(json!({
                                    "role": "user",
                                    "content": [{ "type": "image_url", "image_url": { "url": url } }],
                                }));
                            }
                            Some("text") => messages.push(json!({
                                "role": "user",
                                "content": block.get("text").and_then(Value::as_str).unwrap_or(""),
                            })),
                            _ => {}
                        }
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
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.get("name").and_then(Value::as_str).unwrap_or(""),
                        "description": tool.get("description").and_then(Value::as_str).unwrap_or(""),
                        "parameters": tool.get("input_schema").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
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

/// OpenAI chat completion response -> Claude Messages response.
pub fn openai_response_to_claude(body: &Value, model: &str) -> Value {
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let message = choice.get("message").cloned().unwrap_or_else(|| json!({}));
    let mut content: Vec<Value> = Vec::new();
    if let Some(text) = message.get("content").and_then(Value::as_str)
        && !text.is_empty()
    {
        content.push(json!({ "type": "text", "text": text }));
    }
    if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
        for call in tool_calls {
            let function = call.get("function").cloned().unwrap_or_else(|| json!({}));
            content.push(json!({
                "type": "tool_use",
                "id": call.get("id").and_then(Value::as_str).unwrap_or(""),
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
    let input_tokens = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
    let output_tokens = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);

    json!({
        "id": body.get("id").and_then(Value::as_str).unwrap_or("msg"),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": { "input_tokens": input_tokens, "output_tokens": output_tokens },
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
                                "arguments": item.get("arguments").and_then(Value::as_str).unwrap_or("{}"),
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
    let usage = body.get("usage").cloned().unwrap_or_else(|| json!({}));
    let input_tokens = usage.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0);
    let output_tokens = usage.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0);
    json!({
        "id": format!("resp_{}", uuid::Uuid::new_v4().simple()),
        "object": "response",
        "created_at": chrono::Utc::now().timestamp(),
        "status": "completed",
        "model": model,
        "output": [{
            "type": "message",
            "id": format!("msg_{}", uuid::Uuid::new_v4().simple()),
            "status": "completed",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": text, "annotations": [] }],
        }],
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
    if let Some(text) = message.get("content").and_then(Value::as_str) {
        let chunk = json!({
            "id": id, "object": "chat.completion.chunk", "created": created, "model": model,
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }],
        });
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    let finish = choice.get("finish_reason").and_then(Value::as_str).unwrap_or("stop");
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
