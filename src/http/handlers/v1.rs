use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::chat::{self, ClientFormat};
use crate::services::gateway::providers;
use crate::services::storage::combos;

#[laravel::query]
pub struct ModelListQuery {
    kind: Option<String>,
}

pub async fn models(Query(query): Query<ModelListQuery>) -> laravel::Result<Json<Value>> {
    let kind = query.kind.filter(|value| !value.is_empty() && value != "all");
    let mut data = crate::services::gateway::model_catalog::openai_model_list(kind.as_deref()).await;
    for combo in combos::list().await? {
        if let Some(name) = combo.get("name").and_then(Value::as_str) {
            data.push(json!({
                "id": name,
                "object": "model",
                "created": 0,
                "owned_by": "combo",
                "name": name,
            }));
        }
    }
    Ok(Json(json!({ "object": "list", "data": data })))
}

pub async fn chat_completions(request: Request) -> laravel::Result<Response> {
    chat::handle(request, ClientFormat::OpenAi).await
}

pub async fn messages(request: Request) -> laravel::Result<Response> {
    chat::handle(request, ClientFormat::Claude).await
}

pub async fn responses(request: Request) -> laravel::Result<Response> {
    chat::handle(request, ClientFormat::Responses).await
}

pub async fn embeddings(request: Request) -> laravel::Result<Response> {
    crate::services::gateway::media::embeddings(request).await
}

pub async fn images(request: Request) -> laravel::Result<Response> {
    crate::services::gateway::media::images(request).await
}

pub async fn audio_speech(request: Request) -> laravel::Result<Response> {
    crate::services::gateway::media::audio_speech(request).await
}

pub async fn audio_transcriptions(
    input: laravel::validation::ValidRequest<crate::services::gateway::media::SttForm>,
) -> laravel::Result<Response> {
    crate::services::gateway::media::audio_transcriptions(input).await
}

pub async fn retrieve_model(Params((provider, model)): Params<(String, String)>) -> Json<Value> {
    Json(json!({
        "id": format!("{provider}/{model}"),
        "object": "model",
        "created": 0,
        "owned_by": provider,
    }))
}

pub async fn retrieve_bare_model(Params(model): Params<String>) -> laravel::Result<Json<Value>> {
    let normalized = model.strip_suffix("[1m]").unwrap_or(&model);
    let owned_by = if combos::find_by_name(normalized).await?.is_some() {
        "combo"
    } else {
        "9router"
    };
    Ok(Json(json!({
        "id": model,
        "object": "model",
        "created": 0,
        "owned_by": owned_by,
        "name": normalized,
    })))
}

/// Management model catalog used by the dashboard `/api/models`.
pub async fn catalog() -> Json<Value> {
    let mut providers_out = Vec::new();
    for entry in providers::all() {
        let alias = providers::alias_of(entry);
        let models: Vec<Value> = crate::services::gateway::model_catalog::models_or_seed(entry)
            .await
            .into_iter()
            .filter_map(|model| {
                let id = model.get("id").and_then(Value::as_str)?;
                Some(json!({
                    "id": format!("{alias}/{id}"),
                    "name": model.get("name").and_then(Value::as_str).unwrap_or(id),
                    "kind": model.get("kind").or_else(|| model.get("type")).and_then(Value::as_str).unwrap_or("llm"),
                    "contextLength": model.get("contextLength").or_else(|| model.get("context_length")).and_then(Value::as_i64),
                    "pricing": model.get("pricing").cloned(),
                }))
            })
            .collect();
        providers_out.push(json!({
            "id": providers::id_of(entry),
            "alias": alias,
            "name": entry.get("name").and_then(Value::as_str).unwrap_or(alias),
            "models": models,
        }));
    }
    Json(json!({ "providers": providers_out }))
}
