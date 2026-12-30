use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::services::gateway::providers;
use crate::services::storage::{combos, providers as provider_store, settings};

fn string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// `GET /api/models/alias` — model alias map.
pub async fn alias_index() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let aliases = settings.get("modelAliases").cloned().unwrap_or_else(|| json!({}));
    Ok(Json(json!({ "aliases": aliases })))
}

/// `PUT /api/models/alias` — replace or merge aliases (`{ alias: "provider/model" }`).
pub async fn alias_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let incoming = body
        .get("aliases")
        .or_else(|| body.get("map"))
        .cloned()
        .unwrap_or_else(|| body.clone());
    let mut current = settings::read().await?;
    let mut aliases = current
        .get("modelAliases")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(map) = incoming.as_object() {
        for (alias, target) in map {
            if target.is_null() {
                aliases.remove(alias);
            } else if let Some(target) = target.as_str() {
                aliases.insert(alias.clone(), json!(target));
            }
        }
    }
    if let Some(object) = current.as_object_mut() {
        object.insert("modelAliases".into(), Value::Object(aliases.clone()));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "aliases": aliases })))
}

/// `GET /api/models/custom` — custom model definitions.
pub async fn custom_index() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let models = settings.get("customModels").cloned().unwrap_or_else(|| json!([]));
    Ok(Json(json!({ "models": models })))
}

/// `POST /api/models/custom` — append a custom model.
pub async fn custom_store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(id) = body.get("id").and_then(Value::as_str).map(str::to_string) else {
        return Ok(Response::new(Json(json!({ "error": "Missing model id" }))).with_status(400));
    };
    let mut current = settings::read().await?;
    let mut models = current
        .get("customModels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut entry = body.clone();
    if let Some(map) = entry.as_object_mut() {
        map.entry("id").or_insert_with(|| json!(id));
    }
    models.retain(|model| model.get("id").and_then(Value::as_str) != Some(id.as_str()));
    models.push(entry.clone());
    if let Some(object) = current.as_object_mut() {
        object.insert("customModels".into(), Value::Array(models));
    }
    settings::write(&current).await?;
    Ok(Response::new(Json(json!({ "model": entry }))).with_status(201))
}

#[laravel::query]
pub struct CustomModelDeleteQuery {
    id: Option<String>,
    #[serde(rename = "providerAlias")]
    provider_alias: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// `DELETE /api/models/custom` — remove a custom model by query string or JSON body.
pub async fn custom_destroy(
    Query(query): Query<CustomModelDeleteQuery>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = query
        .id
        .or_else(|| body.get("id").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let provider_alias = query
        .provider_alias
        .or_else(|| body.get("providerAlias").and_then(Value::as_str).map(str::to_string));
    let kind = query
        .kind
        .or_else(|| body.get("type").and_then(Value::as_str).map(str::to_string));
    let mut current = settings::read().await?;
    let mut models = current
        .get("customModels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let before = models.len();
    models.retain(|model| {
        let same_id = model.get("id").and_then(Value::as_str) == Some(id.as_str());
        if !same_id {
            return true;
        }
        if let Some(ref alias) = provider_alias
            && let Some(m_alias) = model.get("providerAlias").and_then(Value::as_str)
            && m_alias != alias
        {
            return true;
        }
        if let Some(ref k) = kind
            && let Some(m_kind) = model.get("type").and_then(Value::as_str)
            && m_kind != k
        {
            return true;
        }
        false
    });
    if let Some(object) = current.as_object_mut() {
        object.insert("customModels".into(), Value::Array(models.clone()));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "ok": true, "removed": before != models.len() })))
}

/// `GET /api/models/disabled` — disabled model ids.
pub async fn disabled_index() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let models = settings.get("disabledModels").cloned().unwrap_or_else(|| json!([]));
    Ok(Json(json!({ "models": models })))
}

/// `POST /api/models/disabled` — replace the disabled model list.
pub async fn disabled_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let models = string_list(body.get("models").or_else(|| body.get("disabled")));
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("disabledModels".into(), json!(models));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "models": models })))
}

/// `GET /api/models/availability` — provider/model availability from active connections.
pub async fn availability() -> laravel::Result<Json<Value>> {
    let connections = provider_store::list().await?;
    let active: Vec<String> = connections
        .iter()
        .filter(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
        .filter_map(|c| c.get("provider").and_then(Value::as_str).map(str::to_string))
        .collect();
    let mut providers_out = Vec::new();
    for entry in providers::all() {
        let id = providers::id_of(entry);
        let alias = providers::alias_of(entry);
        let available = active.iter().any(|p| p == id || p == alias);
        providers_out.push(json!({
            "id": id,
            "alias": alias,
            "available": available,
            "connections": active.iter().filter(|p| p.as_str() == id || p.as_str() == alias).count(),
            "models": providers::models(entry).len(),
        }));
    }
    Ok(Json(json!({ "providers": providers_out })))
}

/// `POST /api/models/test` — probe a model via an active connection or media dispatcher.
pub async fn test_model(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
    let explicit_kind = body
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    if model.is_empty() {
        return Ok(Json(json!({ "ok": false, "valid": false, "error": "Missing model" })));
    }
    if combos::find_by_name(model).await?.is_some() {
        return Ok(Json(
            json!({ "ok": true, "valid": true, "kind": "combo", "model": model }),
        ));
    }
    let (provider, model_id) = model.split_once('/').unwrap_or(("", model));
    if provider.is_empty()
        && let Some(kind) = explicit_kind
        && kind != "llm"
    {
        return Ok(Json(
            crate::services::gateway::media::probe_model(model, "", kind).await,
        ));
    }
    if !provider.is_empty() {
        let effective_kind = explicit_kind
            .map(str::to_string)
            .unwrap_or_else(|| crate::services::gateway::media::infer_model_kind(provider, model_id));
        if effective_kind != "llm" {
            return Ok(Json(
                crate::services::gateway::media::probe_model(provider, model_id, &effective_kind).await,
            ));
        }
        let entry = providers::find(provider);
        let canonical = entry.map(providers::id_of).unwrap_or(provider);
        let conns = provider_store::list_by_provider(canonical).await?;
        let active_conn = conns
            .iter()
            .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true));
        if let Some(conn) = active_conn {
            let mut result = crate::services::gateway::chat::probe_connection_with_endpoint(
                conn,
                Some(model_id),
                "/api/models/test",
            )
            .await;
            if let Some(obj) = result.as_object_mut() {
                obj.insert("kind".into(), json!("provider"));
                obj.insert("probed".into(), json!(true));
            }
            return Ok(Json(result));
        }
        if entry.is_some() {
            return Ok(Json(json!({
                "ok": true,
                "valid": true,
                "kind": "provider",
                "provider": canonical,
                "model": model_id,
                "probed": false,
            })));
        }
        return Ok(Json(
            json!({ "ok": false, "valid": false, "error": "Provider not configured", "provider": provider }),
        ));
    }
    for entry in providers::all() {
        if providers::models(entry)
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(model))
        {
            let canonical = providers::id_of(entry);
            let conns = provider_store::list_by_provider(canonical).await?;
            if let Some(conn) = conns
                .iter()
                .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
            {
                let mut result = crate::services::gateway::chat::probe_connection_with_endpoint(
                    conn,
                    Some(model),
                    "/api/models/test",
                )
                .await;
                if let Some(obj) = result.as_object_mut() {
                    obj.insert("kind".into(), json!("registry"));
                    obj.insert("probed".into(), json!(true));
                }
                return Ok(Json(result));
            }
            return Ok(Json(json!({
                "ok": true,
                "valid": true,
                "kind": "registry",
                "provider": canonical,
                "model": model,
                "probed": false,
            })));
        }
    }
    Ok(Json(json!({ "ok": false, "valid": false, "error": "Model not found" })))
}

/// `POST /api/models/catalog-sync` — fetch & cache live catalogs from public and connected providers.
pub async fn catalog_sync(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let force = body.get("force").and_then(Value::as_bool).unwrap_or(false);
    let mut snapshot = crate::services::gateway::model_catalog::sync_all(force).await;
    if let Some(obj) = snapshot.as_object_mut() {
        obj.insert("ok".into(), json!(true));
    }
    Ok(Json(snapshot))
}

/// `GET /api/pricing` — per-model pricing from the registry.
pub async fn pricing() -> laravel::Result<Json<Value>> {
    let mut models = Map::new();
    for entry in providers::all() {
        let alias = providers::alias_of(entry);
        for model in crate::services::gateway::model_catalog::models_or_seed(entry).await {
            let Some(id) = model.get("id").and_then(Value::as_str) else {
                continue;
            };
            let key = format!("{alias}/{id}");
            let price = model.get("pricing").cloned().unwrap_or_else(|| json!({}));
            models.insert(key, price);
        }
    }
    Ok(Json(json!({ "pricing": models })))
}

#[laravel::query]
pub struct AliasDeleteQuery {
    alias: Option<String>,
}

/// `DELETE /api/models/alias` — remove an alias by `?alias=` or JSON `{ alias }`.
pub async fn alias_destroy(Query(query): Query<AliasDeleteQuery>, request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let target = query
        .alias
        .or_else(|| body.get("alias").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let mut current = settings::read().await?;
    let mut aliases = current
        .get("modelAliases")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !target.is_empty() {
        aliases.remove(&target);
    }
    if let Some(object) = current.as_object_mut() {
        object.insert("modelAliases".into(), Value::Object(aliases.clone()));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "aliases": aliases })))
}

#[laravel::query]
pub struct DisabledDeleteQuery {
    model: Option<String>,
}

/// `DELETE /api/models/disabled` — remove one disabled model or clear all.
pub async fn disabled_destroy(
    Query(query): Query<DisabledDeleteQuery>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let target = query
        .model
        .or_else(|| {
            body.get("model")
                .or_else(|| body.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    let mut current = settings::read().await?;
    let mut models = string_list(current.get("disabledModels"));
    if target.is_empty() {
        models.clear();
    } else {
        models.retain(|m| m != &target);
    }
    if let Some(object) = current.as_object_mut() {
        object.insert("disabledModels".into(), json!(models));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "models": models })))
}

/// `PATCH /api/pricing` — merge custom pricing overrides into settings.
pub async fn pricing_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut current = settings::read().await?;
    let mut overrides = current
        .get("customPricing")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(map) = body.as_object() {
        for (k, v) in map {
            overrides.insert(k.clone(), v.clone());
        }
    }
    if let Some(object) = current.as_object_mut() {
        object.insert("customPricing".into(), Value::Object(overrides.clone()));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "ok": true, "pricing": overrides })))
}

/// `DELETE /api/pricing` — clear custom pricing overrides.
pub async fn pricing_destroy() -> laravel::Result<Json<Value>> {
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("customPricing".into(), json!({}));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "ok": true })))
}
