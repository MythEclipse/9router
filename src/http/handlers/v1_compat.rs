use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::chat::{self, ClientFormat};
use crate::services::gateway::providers;
use crate::services::gateway::translator;
use crate::services::storage::{combos, kv, now_iso};

fn openai_model_list() -> Vec<Value> {
    providers::openai_model_list(None)
}

/// `GET /api/v1beta/models` — Gemini-compatible model listing.
pub async fn v1beta_models() -> Json<Value> {
    let models = translator::openai_models_to_gemini(&openai_model_list());
    Json(json!({ "models": models }))
}

/// `POST /api/v1beta/models/{model}:generateContent` and `:streamGenerateContent`.
pub async fn v1beta_model(Params(model_path): Params<String>, request: Request) -> laravel::Result<Response> {
    let (raw_model, action) = match model_path.rsplit_once(':') {
        Some((model, action)) => (model.to_string(), action.to_string()),
        None => (model_path.clone(), "generateContent".to_string()),
    };
    let model = raw_model.strip_prefix("models/").unwrap_or(&raw_model).to_string();
    let stream = action == "streamGenerateContent";
    let mut body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(map) = body.as_object_mut() {
        map.insert("model".into(), json!(model));
        map.insert("stream".into(), json!(stream));
    }
    chat::handle_value(request, ClientFormat::Gemini, body).await
}

/// `POST /api/v1/messages/count_tokens` — Claude-compatible token count estimate.
pub async fn count_tokens(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut text = String::new();
    if let Some(system) = body.get("system") {
        match system {
            Value::String(s) => text.push_str(s),
            Value::Array(blocks) => {
                for block in blocks {
                    if let Some(s) = block.get("text").and_then(Value::as_str) {
                        text.push_str(s);
                    }
                }
            }
            _ => {}
        }
    }
    for message in body.get("messages").and_then(Value::as_array).into_iter().flatten() {
        match message.get("content") {
            Some(Value::String(s)) => text.push_str(s),
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    if let Some(s) = block.get("text").and_then(Value::as_str) {
                        text.push_str(s);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(tools) = body.get("tools") {
        text.push_str(&serde_json::to_string(tools).unwrap_or_default());
    }
    // Roughly 4 characters per token, matching the legacy estimator.
    let tokens = ((text.chars().count() as f64) / 4.0).ceil() as i64;
    Ok(Json(json!({ "input_tokens": tokens.max(1) })))
}

/// `POST /api/v1/responses/compact` — compact a conversation into a shorter transcript.
pub async fn compact_responses(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(model) = body.get("model").and_then(Value::as_str).map(str::to_string) else {
        return Ok(Response::new(Json(json!({
            "error": { "message": "Missing model", "type": "invalid_request_error" }
        })))
        .with_status(400));
    };
    let input = body.get("input").cloned().unwrap_or_else(|| json!([]));
    let mut compact = json!({
        "model": model,
        "instructions": "Produce a concise compact summary of the conversation below, preserving facts, decisions, identifiers, code, and open questions.",
        "input": input,
        "stream": false,
    });
    if let Some(map) = compact.as_object_mut() {
        map.insert("model".into(), json!(model));
    }
    chat::handle_value(request, ClientFormat::Responses, compact).await
}

/// `GET /api/v1/models/info` — detailed model catalogue with pricing and capabilities.
pub async fn models_info() -> laravel::Result<Json<Value>> {
    let mut out = Vec::new();
    for entry in providers::all() {
        let alias = providers::alias_of(entry);
        for model in providers::models(entry) {
            let Some(id) = model.get("id").and_then(Value::as_str) else {
                continue;
            };
            out.push(json!({
                "id": format!("{alias}/{id}"),
                "object": "model",
                "provider": providers::id_of(entry),
                "providerAlias": alias,
                "name": model.get("name").and_then(Value::as_str).unwrap_or(id),
                "kind": model.get("kind").or_else(|| model.get("type")).and_then(Value::as_str).unwrap_or("llm"),
                "contextLength": model.get("contextLength").or_else(|| model.get("context_length")).and_then(Value::as_i64),
                "maxOutputTokens": model.get("maxOutputTokens").or_else(|| model.get("max_output_tokens")).and_then(Value::as_i64),
                "capabilities": model.get("capabilities").cloned().unwrap_or_else(|| json!([])),
                "pricing": model.get("pricing").cloned(),
            }));
        }
    }
    for combo in combos::list().await.unwrap_or_default() {
        if let Some(name) = combo.get("name").and_then(Value::as_str) {
            out.push(json!({
                "id": name,
                "object": "model",
                "provider": "combo",
                "providerAlias": "combo",
                "name": name,
                "kind": combo.get("kind").and_then(Value::as_str).unwrap_or("llm"),
                "contextLength": combo.get("contextWindow").and_then(Value::as_i64),
            }));
        }
    }
    Ok(Json(json!({ "object": "list", "data": out })))
}

/// `GET /api/v1/audio/voices` — available TTS voices.
pub async fn audio_voices() -> Json<Value> {
    let openai_voices = [
        "alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer", "verse",
    ];
    let mut voices: Vec<Value> = openai_voices
        .iter()
        .map(|voice| json!({ "id": voice, "name": voice, "provider": "openai" }))
        .collect();
    if let Ok(settings) = crate::services::storage::settings::read().await
        && let Some(extra) = settings.get("voices").and_then(Value::as_array)
    {
        voices.extend(extra.iter().cloned());
    }
    Json(json!({ "voices": voices }))
}

fn file_meta(record: &Value) -> Value {
    json!({
        "id": record.get("id"),
        "object": "file",
        "bytes": record.get("bytes"),
        "created_at": record.get("created_at"),
        "filename": record.get("filename"),
        "purpose": record.get("purpose"),
        "status": record.get("status").unwrap_or(&json!("processed")),
    })
}

/// `POST /api/v1/files` — store an uploaded file (JSON payload or raw text body).
pub async fn store_file(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let filename = body
        .get("filename")
        .or_else(|| body.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("file.txt")
        .to_string();
    let purpose = body
        .get("purpose")
        .and_then(Value::as_str)
        .unwrap_or("batch")
        .to_string();
    let content = match body.get("content").or_else(|| body.get("file")) {
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
        None => body.to_string(),
    };
    let id = format!("file-{}", uuid::Uuid::new_v4().simple());
    let record = json!({
        "id": id,
        "filename": filename,
        "purpose": purpose,
        "bytes": content.len(),
        "created_at": chrono::Utc::now().timestamp(),
        "content": content,
    });
    kv::put("files", &id, &record).await?;
    Ok(Response::new(Json(file_meta(&record))))
}

/// `GET /api/v1/files` — list uploaded files.
pub async fn list_files(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let records = kv::list("files").await?;
    let data: Vec<Value> = records.iter().map(file_meta).collect();
    Ok(Response::new(Json(json!({ "object": "list", "data": data }))))
}

/// `GET /api/v1/files/{id}` — retrieve file metadata (or content when `?content=1`).
pub async fn show_file(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    match kv::get("files", &id).await? {
        Some(record) => Ok(Response::new(Json(file_meta(&record)))),
        None => Ok(Response::new(Json(json!({
            "error": { "message": "File not found", "type": "invalid_request_error" }
        })))
        .with_status(404)),
    }
}

/// `DELETE /api/v1/files/{id}` — remove a file.
pub async fn destroy_file(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    if kv::get("files", &id).await?.is_none() {
        return Ok(Response::new(Json(json!({
            "error": { "message": "File not found", "type": "invalid_request_error" }
        })))
        .with_status(404));
    }
    kv::delete("files", &id).await?;
    Ok(Response::new(Json(
        json!({ "id": id, "object": "file", "deleted": true }),
    )))
}

fn batch_meta(record: &Value) -> Value {
    json!({
        "id": record.get("id"),
        "object": "batch",
        "endpoint": record.get("endpoint"),
        "input_file_id": record.get("input_file_id"),
        "completion_window": record.get("completion_window").unwrap_or(&json!("24h")),
        "status": record.get("status").unwrap_or(&json!("validating")),
        "created_at": record.get("created_at"),
        "in_progress_at": record.get("in_progress_at"),
        "completed_at": record.get("completed_at"),
        "failed_at": record.get("failed_at"),
        "cancelled_at": record.get("cancelled_at"),
        "request_counts": record.get("request_counts").unwrap_or(&json!({ "total": 0, "completed": 0, "failed": 0 })),
        "metadata": record.get("metadata").cloned().unwrap_or(Value::Null),
    })
}

/// `POST /api/v1/batches` — create a batch from an uploaded input file.
pub async fn store_batch(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(input_file_id) = body.get("input_file_id").and_then(Value::as_str) else {
        return Ok(Response::new(Json(json!({
            "error": { "message": "Missing input_file_id", "type": "invalid_request_error" }
        })))
        .with_status(400));
    };
    let endpoint = body
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("/v1/chat/completions")
        .to_string();
    let total = kv::get("files", input_file_id)
        .await?
        .and_then(|file| {
            file.get("content")
                .and_then(Value::as_str)
                .map(|c| c.lines().filter(|l| !l.trim().is_empty()).count() as i64)
        })
        .unwrap_or(0);
    let id = format!("batch_{}", uuid::Uuid::new_v4().simple());
    let record = json!({
        "id": id,
        "input_file_id": input_file_id,
        "endpoint": endpoint,
        "completion_window": body.get("completion_window").and_then(Value::as_str).unwrap_or("24h"),
        "status": "validating",
        "created_at": chrono::Utc::now().timestamp(),
        "request_counts": { "total": total, "completed": 0, "failed": 0 },
        "metadata": body.get("metadata").cloned().unwrap_or(Value::Null),
    });
    kv::put("batches", &id, &record).await?;
    Ok(Response::new(Json(batch_meta(&record))))
}

/// `GET /api/v1/batches` — list batches.
pub async fn list_batches(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let records = kv::list("batches").await?;
    let data: Vec<Value> = records.iter().map(batch_meta).collect();
    Ok(Response::new(Json(json!({ "object": "list", "data": data }))))
}

/// `GET /api/v1/batches/{id}` — retrieve a batch.
pub async fn show_batch(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    match kv::get("batches", &id).await? {
        Some(record) => Ok(Response::new(Json(batch_meta(&record)))),
        None => Ok(Response::new(Json(json!({
            "error": { "message": "Batch not found", "type": "invalid_request_error" }
        })))
        .with_status(404)),
    }
}

/// `POST /api/v1/batches/{id}/cancel` — cancel a batch.
pub async fn cancel_batch(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let Some(mut record) = kv::get("batches", &id).await? else {
        return Ok(Response::new(Json(json!({
            "error": { "message": "Batch not found", "type": "invalid_request_error" }
        })))
        .with_status(404));
    };
    if let Some(map) = record.as_object_mut() {
        map.insert("status".into(), json!("cancelled"));
        map.insert("cancelled_at".into(), json!(chrono::Utc::now().timestamp()));
    }
    kv::put("batches", &id, &record).await?;
    Ok(Response::new(Json(batch_meta(&record))))
}

/// `DELETE /api/v1/batches/{id}` — delete a batch.
pub async fn destroy_batch(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    if kv::get("batches", &id).await?.is_none() {
        return Ok(Response::new(Json(json!({
            "error": { "message": "Batch not found", "type": "invalid_request_error" }
        })))
        .with_status(404));
    }
    kv::delete("batches", &id).await?;
    Ok(Response::new(Json(
        json!({ "id": id, "object": "batch", "deleted": true }),
    )))
}

/// `GET /api/v1` — API root metadata.
pub async fn root() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({
        "object": "api",
        "service": "9router",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": [
            "/v1/chat/completions", "/v1/messages", "/v1/responses", "/v1/models",
            "/v1/embeddings", "/v1/images/generations", "/v1/audio/speech",
            "/v1/audio/transcriptions", "/v1/audio/voices", "/v1/files", "/v1/batches",
            "/v1beta/models",
        ],
    })))
}

/// `POST /api/v1/search` — web search passthrough via an OpenAI-compatible provider model.
pub async fn search(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let query = body
        .get("query")
        .or_else(|| body.get("q"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if query.is_empty() {
        return Ok(Response::new(Json(json!({
            "error": { "message": "Missing query", "type": "invalid_request_error" }
        })))
        .with_status(400));
    }
    let mut forward = body.clone();
    if let Some(map) = forward.as_object_mut() {
        map.entry("model").or_insert_with(|| json!("perplexity/sonar"));
        map.insert("messages".into(), json!([{ "role": "user", "content": query }]));
    }
    chat::handle_value(request, ClientFormat::OpenAi, forward).await
}

/// `POST /api/v1/web/fetch` — fetch a public URL and return bounded text content.
pub async fn web_fetch(request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(raw_url) = body.get("url").and_then(Value::as_str) else {
        return Ok(Response::new(Json(json!({
            "error": { "message": "Missing url", "type": "invalid_request_error" }
        })))
        .with_status(400));
    };
    let (parsed_url, addrs) = match crate::services::gateway::proxy::resolve_and_validate_public_url(raw_url).await {
        Ok(result) => result,
        Err(message) => {
            return Ok(Response::new(Json(json!({
                "error": { "message": message, "type": "invalid_request_error" }
            })))
            .with_status(400));
        }
    };
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(host) = parsed_url.host_str()
        && !addrs.is_empty()
    {
        let bare = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
        builder = builder.resolve_to_addrs(bare, &addrs);
    }
    let client = match builder.build() {
        Ok(client) => client,
        Err(error) => {
            return Ok(Response::new(Json(json!({
                "error": { "message": format!("HTTP client error: {error}"), "type": "server_error" }
            })))
            .with_status(500));
        }
    };
    const MAX_FETCH_BYTES: usize = 2 * 1024 * 1024;
    match client.get(parsed_url.clone()).send().await {
        Ok(response) if response.status().is_success() => {
            let bytes = response.bytes().await.unwrap_or_default();
            if bytes.len() > MAX_FETCH_BYTES {
                return Ok(Response::new(Json(json!({
                    "error": { "message": "Response exceeds 2 MB limit", "type": "invalid_request_error" }
                })))
                .with_status(413));
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Ok(Response::new(Json(json!({
                "url": parsed_url.as_str(),
                "content": text,
                "fetchedAt": now_iso(),
            }))))
        }
        Ok(response) => Ok(Response::new(Json(json!({
            "error": { "message": format!("Upstream returned {}", response.status()), "type": "server_error" }
        })))
        .with_status(502)),
        Err(error) => Ok(Response::new(Json(json!({
            "error": { "message": format!("Fetch failed: {error}"), "type": "server_error" }
        })))
        .with_status(502)),
    }
}

/// `POST /v1/videos/generations` — video generation through OpenAI-compatible providers.
pub async fn video_generations(request: Request) -> laravel::Result<Response> {
    chat::passthrough_tracked(request, "/videos/generations").await
}

/// `POST /v1/videos/edits` — video edits through OpenAI-compatible providers.
pub async fn video_edits(request: Request) -> laravel::Result<Response> {
    chat::passthrough_tracked(request, "/videos/edits").await
}

/// `POST /v1/videos/extensions` — video extensions through OpenAI-compatible providers.
pub async fn video_extensions(request: Request) -> laravel::Result<Response> {
    chat::passthrough_tracked(request, "/videos/extensions").await
}

/// `GET /v1/videos/{id}` — fetch a previously recorded video job.
pub async fn video_show(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    match kv::get("videoJobs", &id).await? {
        Some(job) => Ok(Response::new(Json(job))),
        None => Ok(Response::new(Json(
            json!({ "error": { "message": "Video not found", "type": "invalid_request_error", "code": "not_found" } }),
        ))
        .with_status(404)),
    }
}

/// `GET /v1/streams/{id}` — fetch a recorded stream descriptor.
pub async fn stream_show(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    match kv::get("streams", &id).await? {
        Some(stream) => Ok(Response::new(Json(stream))),
        None => Ok(Response::new(Json(
            json!({ "error": { "message": "Stream not found", "type": "invalid_request_error", "code": "not_found" } }),
        ))
        .with_status(404)),
    }
}

/// `POST /v1/code/sessions/{id}/worker/{worker}` — accept a worker assignment.
pub async fn code_session_worker(
    Params((id, worker)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    if let Err(resp) = chat::authorize_request(&request).await {
        return Ok(resp);
    }
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let record = json!({
        "id": id,
        "worker": worker,
        "status": "accepted",
        "payload": body,
        "createdAt": now_iso(),
    });
    kv::put("codeSessions", &id, &record).await?;
    Ok(Response::new(Json(record)).with_status(202))
}

/// `POST /v1/systemone` — forward to the OpenAI-compatible chat surface.
pub async fn systemone(request: Request) -> laravel::Result<Response> {
    chat::passthrough(request, "/chat/completions").await
}

/// `POST /v1/api/chat` — Ollama-style chat mapped to the OpenAI handler.
pub async fn api_chat(request: Request) -> laravel::Result<Response> {
    chat::handle(request, ClientFormat::OpenAi).await
}
