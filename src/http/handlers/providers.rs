use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::providers;

fn strip_secrets(mut connection: Value) -> Value {
    if let Some(map) = connection.as_object_mut() {
        for key in ["apiKey", "accessToken", "refreshToken", "idToken", "password"] {
            map.remove(key);
        }
    }
    connection
}

pub async fn index() -> laravel::Result<Json<Value>> {
    let connections: Vec<Value> = providers::list().await?.into_iter().map(strip_secrets).collect();
    Ok(Json(json!({ "connections": connections })))
}

fn mirror_proxy_pool_id(body: &mut Value, existing: Option<&Value>) {
    let Some(map) = body.as_object_mut() else {
        return;
    };
    let Some(pool_val) = map.get("proxyPoolId").cloned() else {
        return;
    };
    let mut psd = existing
        .and_then(|e| e.get("providerSpecificData"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(incoming_psd) = map.get("providerSpecificData").and_then(Value::as_object) {
        for (k, v) in incoming_psd {
            psd.insert(k.clone(), v.clone());
        }
    }
    psd.insert("proxyPoolId".into(), pool_val);
    map.insert("providerSpecificData".into(), Value::Object(psd));
}

async fn validate_provider_base_urls(body: &Value) -> Result<(), String> {
    for candidate in [
        body.get("baseUrl").and_then(Value::as_str),
        body.get("providerSpecificData")
            .and_then(|d| d.get("baseUrl"))
            .and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.trim().is_empty())
    {
        crate::services::gateway::proxy::validate_provider_endpoint_url(candidate).await?;
    }
    Ok(())
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let mut body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Err(error) = validate_provider_base_urls(&body).await {
        return Ok(Response::new(Json(json!({ "error": error }))).with_status(400));
    }
    if let Some(id) = body.get("id").and_then(Value::as_str).map(str::to_string)
        && let Some(existing) = providers::get(&id).await?
    {
        mirror_proxy_pool_id(&mut body, Some(&existing));
        if let Some(updated) = providers::update(&id, &body).await? {
            return Ok(Response::new(Json(json!({ "connection": strip_secrets(updated) }))));
        }
    }
    mirror_proxy_pool_id(&mut body, None);
    let created = providers::create(&body).await?;
    Ok(Response::new(Json(json!({ "connection": strip_secrets(created) }))).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match providers::get(&id).await? {
        Some(connection) => Ok(Response::new(Json(strip_secrets(connection)))),
        None => Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let mut body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Err(error) = validate_provider_base_urls(&body).await {
        return Ok(Response::new(Json(json!({ "error": error }))).with_status(400));
    }
    let existing = providers::get(&id).await?;
    if let Some(ref ex) = existing {
        mirror_proxy_pool_id(&mut body, Some(ex));
    }
    match providers::update(&id, &body).await? {
        Some(connection) => Ok(Response::new(Json(strip_secrets(connection)))),
        None => Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>) -> laravel::Result<Response> {
    if providers::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404))
    }
}

use crate::services::gateway::providers as registry;

/// `GET /api/providers/client` — usage-eligible connections with whitelist sanitization and paging.
pub async fn client(request: Request) -> laravel::Result<Json<Value>> {
    use crate::services::quota;
    use crate::services::storage::provider_nodes;

    let q: std::collections::HashMap<String, String> = request
        .uri()
        .query()
        .map(|s| {
            url::form_urlencoded::parse(s.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();

    let provider_filter = q.get("provider").map(String::as_str).unwrap_or("all");
    let account_status = q.get("accountStatus").map(String::as_str).unwrap_or("all");
    let sort = q.get("sort").map(String::as_str).unwrap_or("priority");
    let page_size = q
        .get("pageSize")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(20)
        .min(500);
    let page_req = q
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(1);

    let all_connections = providers::list().await?;
    let all_nodes = provider_nodes::list().await?;
    let node_by_id: std::collections::HashMap<String, Value> = all_nodes
        .into_iter()
        .filter_map(|n| {
            let id = n.get("id").and_then(Value::as_str)?.to_string();
            Some((id, n))
        })
        .collect();

    let safe_fields = [
        "id",
        "provider",
        "authType",
        "name",
        "email",
        "displayName",
        "priority",
        "globalPriority",
        "isActive",
        "defaultModel",
        "testStatus",
        "lastError",
        "lastErrorAt",
        "errorCode",
        "expiresAt",
        "lastUsedAt",
        "consecutiveUseCount",
        "createdAt",
        "updatedAt",
    ];
    let safe_psd = [
        "baseUrl",
        "azureEndpoint",
        "deployment",
        "apiVersion",
        "accountId",
        "region",
        "projectId",
        "resourceUrl",
        "proxyPoolId",
        "connectionProxyEnabled",
        "githubLogin",
        "githubName",
        "githubEmail",
        "githubUserId",
        "username",
        "firstName",
        "lastName",
        "authMethod",
        "authKind",
        "profileArn",
        "nodeName",
        "quotaEnabled",
        "quotaPath",
    ];

    let eligible: Vec<Value> = all_connections
        .into_iter()
        .filter(|c| {
            let prov = c.get("provider").and_then(Value::as_str).unwrap_or("");
            let auth = c.get("authType").and_then(Value::as_str).unwrap_or("oauth");
            quota::is_usage_eligible(prov, auth, node_by_id.get(prov))
        })
        .collect();

    let mut provider_options: Vec<String> = eligible
        .iter()
        .filter_map(|c| c.get("provider").and_then(Value::as_str).map(str::to_string))
        .collect();
    provider_options.sort();
    provider_options.dedup();

    let provider_filtered: Vec<Value> = eligible
        .iter()
        .filter(|c| provider_filter == "all" || c.get("provider").and_then(Value::as_str) == Some(provider_filter))
        .cloned()
        .collect();

    let mut filtered: Vec<Value> = provider_filtered
        .iter()
        .filter(|c| {
            let active = c.get("isActive").and_then(Value::as_bool).unwrap_or(true);
            match account_status {
                "active" => active,
                "inactive" => !active,
                _ => true,
            }
        })
        .cloned()
        .collect();

    filtered.sort_by(|a, b| {
        let pa = a.get("provider").and_then(Value::as_str).unwrap_or("");
        let pb = b.get("provider").and_then(Value::as_str).unwrap_or("");
        if sort == "provider" {
            pa.cmp(pb)
        } else {
            let prio_a = a.get("priority").and_then(Value::as_i64).unwrap_or(i64::MAX);
            let prio_b = b.get("priority").and_then(Value::as_i64).unwrap_or(i64::MAX);
            prio_a.cmp(&prio_b).then_with(|| pa.cmp(pb))
        }
    });

    let total = filtered.len();
    let total_pages = (total.div_ceil(page_size)).max(1);
    let page = page_req.clamp(1, total_pages);
    let offset = (page - 1) * page_size;
    let slice: Vec<Value> = filtered
        .into_iter()
        .skip(offset)
        .take(page_size)
        .map(|conn| {
            let mut out = serde_json::Map::new();
            for field in safe_fields {
                if let Some(val) = conn.get(field) {
                    out.insert(field.to_string(), val.clone());
                }
            }
            if let Some(psd) = conn.get("providerSpecificData").and_then(Value::as_object) {
                let mut clean_psd = serde_json::Map::new();
                for field in safe_psd {
                    if let Some(val) = psd.get(field) {
                        clean_psd.insert(field.to_string(), val.clone());
                    }
                }
                if !clean_psd.is_empty() {
                    out.insert("providerSpecificData".into(), Value::Object(clean_psd));
                }
            }
            Value::Object(out)
        })
        .collect();

    Ok(Json(json!({
        "connections": slice,
        "providerOptions": provider_options,
        "pagination": {
            "page": page,
            "pageSize": page_size,
            "total": total,
            "totalPages": total_pages,
        },
        "totals": {
            "eligibleConnections": eligible.len(),
            "providerFilteredConnections": provider_filtered.len(),
        },
    })))
}

/// `GET /api/providers/suggested-models` — fetch & cache a provider's live catalog URL, or list cached models.
pub async fn suggested_models(request: Request) -> Json<Value> {
    let query: std::collections::HashMap<String, String> = request
        .uri()
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(target_url) = query.get("url").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let kind = query.get("type").map(String::as_str).unwrap_or("openai");
        let force = matches!(query.get("refresh").map(String::as_str), Some("1" | "true"));
        let res = crate::services::gateway::model_catalog::fetch_suggested_url(target_url, kind, force).await;
        return Json(json!({
            "data": res.models,
            "models": res.models,
            "source": res.source,
            "cached": res.cached,
            "stale": res.stale,
            "fetchedAt": res.fetched_at,
            "error": res.error,
        }));
    }

    let mut models = Vec::new();
    for entry in registry::all() {
        let provider = registry::alias_of(entry);
        for model in crate::services::gateway::model_catalog::models_or_seed(entry).await {
            if let Some(model_id) = model.get("id").and_then(Value::as_str) {
                models.push(json!({
                    "id": format!("{provider}/{model_id}"),
                    "provider": provider,
                    "model": model_id,
                }));
            }
        }
    }
    Json(json!({ "models": models, "data": models }))
}

/// `POST /api/providers/validate` — validate a provider payload against the registry.
pub async fn validate(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let provider = body
        .get("provider")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if provider.is_empty() {
        return Ok(Json(json!({ "ok": false, "errors": ["Missing provider"] })));
    }
    let known = registry::find(provider).is_some();
    let has_credentials = body.get("apiKey").and_then(Value::as_str).is_some()
        || body.get("accessToken").and_then(Value::as_str).is_some()
        || body.get("baseUrl").and_then(Value::as_str).is_some();
    let mut errors = Vec::new();
    if !known {
        errors.push("Unknown provider");
    }
    if !has_credentials {
        errors.push("Missing credentials or baseUrl");
    }
    Ok(Json(json!({
        "ok": errors.is_empty(),
        "provider": provider,
        "known": known,
        "errors": errors,
    })))
}

/// `POST /api/providers/test` — test a provider configuration or existing connection.
pub async fn test(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let model = body.get("model").and_then(Value::as_str);
    if let Some(conn_id) = body
        .get("connectionId")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        && let Some(conn) = providers::get(conn_id).await?
    {
        let mut result = crate::services::gateway::chat::probe_connection(&conn, model).await;
        if let Some(obj) = result.as_object_mut() {
            let p = conn.get("provider").and_then(Value::as_str).unwrap_or("");
            obj.insert("known".into(), json!(registry::find(p).is_some()));
            obj.insert("configured".into(), json!(true));
        }
        return Ok(Json(result));
    }

    let provider = body.get("provider").and_then(Value::as_str).unwrap_or("");
    let known = registry::find(provider).is_some();
    let connections = if provider.is_empty() {
        providers::list().await?
    } else {
        providers::list_by_provider(provider).await?
    };
    let configured = !connections.is_empty();
    if let Some(first_active) = connections
        .iter()
        .find(|c| c.get("isActive").and_then(Value::as_bool).unwrap_or(true))
    {
        let mut result = crate::services::gateway::chat::probe_connection(first_active, model).await;
        if let Some(obj) = result.as_object_mut() {
            obj.insert("known".into(), json!(known));
            obj.insert("configured".into(), json!(configured));
            obj.insert("connections".into(), json!(connections.len()));
        }
        return Ok(Json(result));
    }
    Ok(Json(json!({
        "ok": false,
        "valid": false,
        "provider": provider,
        "known": known,
        "configured": configured,
        "connections": connections.len(),
        "error": if configured { "No active connection" } else { "No connection configured" },
    })))
}

fn is_zero_price(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v == 0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().is_ok_and(|v| v == 0.0),
        _ => false,
    }
}

/// `GET /api/providers/kilo/free-models` — list free models for the Kilo Code provider.
pub async fn kilo_free_models() -> Json<Value> {
    let mut models = Vec::new();
    if let Some(entry) = registry::find("kilocode") {
        for model in crate::services::gateway::model_catalog::models_or_seed(entry).await {
            let id = model.get("id").and_then(Value::as_str).unwrap_or("");
            let is_free = model.get("isFree").and_then(Value::as_bool) == Some(true)
                || id.ends_with(":free")
                || model
                    .get("pricing")
                    .and_then(Value::as_object)
                    .is_some_and(|p| is_zero_price(p.get("prompt")) && is_zero_price(p.get("completion")));
            if is_free {
                models.push(model);
            }
        }
    }
    Json(json!({ "models": models }))
}

/// `GET /api/providers/web-login` — report browser web-login availability.
pub async fn web_login_status() -> Json<Value> {
    Json(json!({
        "profiles": ["default"],
        "status": "idle",
        "supported": false,
    }))
}

/// `POST /api/providers/web-login` — unsupported on headless server builds.
pub async fn web_login_start() -> Response {
    Response::new(Json(json!({
        "ok": false,
        "status": "error",
        "error": "Interactive browser web-login is not available on headless server builds. Use OAuth or API key login instead.",
    })))
    .with_status(501)
}

/// `DELETE /api/providers/web-login` — cancel stub.
pub async fn web_login_cancel() -> Json<Value> {
    Json(json!({ "ok": true, "status": "cancelled" }))
}

/// `GET /api/providers/{id}/models` — live cached models available for a connection.
pub async fn models(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let Some(connection) = providers::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404));
    };
    let force = request.uri().query().is_some_and(|q| {
        url::form_urlencoded::parse(q.as_bytes()).any(|(k, v)| k == "refresh" && matches!(v.as_ref(), "1" | "true"))
    });
    let res = crate::services::gateway::model_catalog::get_models_for_connection(&connection, force).await;
    Ok(Response::new(Json(json!({
        "models": res.models,
        "source": res.source,
        "cached": res.cached,
        "stale": res.stale,
        "fetchedAt": res.fetched_at,
        "error": res.error,
    }))))
}

/// `POST /api/providers/{id}/test` — probe a stored connection using the real upstream client payload.
pub async fn test_connection(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let Some(connection) = providers::get(&id).await? else {
        return Ok(Response::new(Json(json!({
            "ok": false,
            "valid": false,
            "error": "Provider connection not found",
            "diagnosis": { "type": "not_found", "message": "Provider connection not found" },
        })))
        .with_status(404));
    };
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let model = body.get("model").and_then(Value::as_str);
    let result = crate::services::gateway::chat::probe_connection(&connection, model).await;
    Ok(Response::new(Json(result)))
}

/// `GET /api/providers/{id}/overrides` — stored model overrides for a connection.
pub async fn overrides_show(Params(id): Params<String>) -> laravel::Result<Response> {
    let Some(connection) = providers::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404));
    };
    Ok(Response::new(Json(json!({
        "overrides": connection.get("modelOverrides").cloned().unwrap_or_else(|| json!({})),
    }))))
}

/// `PUT /api/providers/{id}/overrides` — set model overrides for a connection.
pub async fn overrides_update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let overrides = body.get("overrides").cloned().unwrap_or(body);
    match providers::update(&id, &json!({ "modelOverrides": overrides })).await? {
        Some(updated) => Ok(Response::new(Json(json!({
            "overrides": updated.get("modelOverrides").cloned().unwrap_or_else(|| json!({})),
        })))),
        None => Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404)),
    }
}
