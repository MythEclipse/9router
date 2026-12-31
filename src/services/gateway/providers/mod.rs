use std::sync::OnceLock;

use serde_json::Value;

static REGISTRY: OnceLock<Vec<Value>> = OnceLock::new();

const RAW: &str = include_str!("registry.json");

pub fn all() -> &'static Vec<Value> {
    REGISTRY.get_or_init(|| serde_json::from_str::<Vec<Value>>(RAW).unwrap_or_default())
}

/// Match a provider by id, alias, uiAlias or any alias in `aliases`.
pub fn find(name: &str) -> Option<&'static Value> {
    let needle = name.trim();
    if needle.is_empty() {
        return None;
    }
    all().iter().find(|entry| {
        let id = entry.get("id").and_then(Value::as_str);
        let alias = entry.get("alias").and_then(Value::as_str);
        let ui_alias = entry.get("uiAlias").and_then(Value::as_str);
        if id == Some(needle) || alias == Some(needle) || ui_alias == Some(needle) {
            return true;
        }
        entry
            .get("aliases")
            .and_then(Value::as_array)
            .map(|aliases| aliases.iter().any(|a| a.as_str() == Some(needle)))
            .unwrap_or(false)
    })
}

pub fn id_of(entry: &Value) -> &str {
    entry.get("id").and_then(Value::as_str).unwrap_or("")
}

/// Public alias used in `/v1/models` ids (`alias/model`).
pub fn alias_of(entry: &Value) -> &str {
    entry
        .get("alias")
        .and_then(Value::as_str)
        .or_else(|| entry.get("id").and_then(Value::as_str))
        .unwrap_or("")
}

pub fn base_url(entry: &Value) -> Option<&str> {
    entry
        .get("transport")
        .and_then(|t| t.get("baseUrl"))
        .and_then(Value::as_str)
        .or_else(|| {
            entry
                .get("transport")
                .and_then(|t| t.get("baseUrls"))
                .and_then(Value::as_array)
                .and_then(|list| list.first())
                .and_then(Value::as_str)
        })
        .or_else(|| {
            entry
                .get("transports")
                .and_then(Value::as_array)
                .and_then(|list| list.first())
                .and_then(|t| t.get("baseUrl"))
                .and_then(Value::as_str)
        })
}

pub fn force_stream(entry: &Value) -> bool {
    entry
        .get("transport")
        .and_then(|t| t.get("forceStream"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn no_auth(entry: &Value) -> bool {
    entry
        .get("transport")
        .and_then(|t| t.get("noAuth"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub fn timeout_ms(entry: &Value) -> Option<u64> {
    entry
        .get("transport")
        .and_then(|t| t.get("timeoutMs"))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
}

pub fn stall_timeout_ms(entry: &Value) -> Option<u64> {
    entry
        .get("transport")
        .and_then(|t| t.get("stallTimeoutMs"))
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
}

pub fn format(entry: &Value) -> &str {
    entry
        .get("transport")
        .and_then(|t| t.get("format"))
        .and_then(Value::as_str)
        .unwrap_or("openai")
}

pub fn models(entry: &Value) -> &[Value] {
    entry
        .get("models")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Build the OpenAI `/v1/models` payload: one `{alias}/{model}` entry per static model,
/// with non-chat kinds excluded unless explicitly requested.
pub fn openai_model_list(kind: Option<&str>) -> Vec<Value> {
    let mut out = Vec::new();
    for entry in all() {
        let alias = alias_of(entry);
        for model in models(entry) {
            let Some(model_id) = model.get("id").and_then(Value::as_str) else {
                continue;
            };
            let model_kind = model
                .get("kind")
                .or_else(|| model.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("llm");
            let normalized = match model_kind {
                "image" => "image",
                "tts" => "tts",
                "embedding" => "embedding",
                "stt" => "stt",
                "video" => "video",
                "imageToText" => "imageToText",
                "systemone" => "systemone",
                _ => "llm",
            };
            let wanted = kind.unwrap_or("llm");
            if normalized != wanted {
                continue;
            }
            out.push(serde_json::json!({
                "id": format!("{alias}/{model_id}"),
                "object": "model",
                "created": 0,
                "owned_by": alias,
                "name": model.get("name").and_then(Value::as_str).unwrap_or(model_id),
            }));
        }
    }
    out
}

/// Every static model id across providers, optionally filtered by provider alias/id.
pub fn model_ids(provider: Option<&str>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in all() {
        let alias = alias_of(entry);
        let id = id_of(entry);
        if let Some(filter) = provider
            && alias != filter
            && id != filter
        {
            continue;
        }
        for model in models(entry) {
            if let Some(model_id) = model.get("id").and_then(Value::as_str) {
                out.push((alias.to_string(), model_id.to_string()));
            }
        }
    }
    out
}

pub fn has_model(alias_or_id: &str, model_id: &str) -> bool {
    let Some(entry) = find(alias_or_id) else {
        return false;
    };
    models(entry)
        .iter()
        .any(|model| model.get("id").and_then(Value::as_str) == Some(model_id))
}

/// The model id the upstream expects for a registry model: `upstreamModelId` when the
/// entry declares one, otherwise the id the client asked for.
pub fn upstream_model_id(entry: &Value, model_id: &str) -> String {
    models(entry)
        .iter()
        .find(|model| model.get("id").and_then(Value::as_str) == Some(model_id))
        .and_then(|model| model.get("upstreamModelId").and_then(Value::as_str))
        .unwrap_or(model_id)
        .to_string()
}

/// Look up a media config block (e.g. `embeddingConfig`, `ttsConfig`, `systemoneConfig`) on a registry entry.
pub fn media_config<'a>(entry: &'a Value, key: &str) -> Option<&'a Value> {
    entry.get(key)
}

/// Look up a single model entry by id on a registry provider.
pub fn find_model<'a>(entry: &'a Value, model_id: &str) -> Option<&'a Value> {
    models(entry)
        .iter()
        .find(|model| model.get("id").and_then(Value::as_str) == Some(model_id))
}
