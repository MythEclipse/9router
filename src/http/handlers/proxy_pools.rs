use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::{proxy, vpn_rotation};
use crate::services::relay_deploy;
use crate::services::storage::{now_iso, providers as provider_store, proxy_pools as store};

pub fn redact_pool(mut pool: Value) -> Value {
    if proxy::is_combo_pool(&pool) {
        let pool_ids = proxy::combo_pool_ids(&pool);
        let strategy = proxy::combo_strategy(&pool).to_string();
        let member_count = pool_ids.len();
        if let Some(map) = pool.as_object_mut() {
            map.remove("relaySecret");
            map.remove("relayDeployConfig");
            map.remove("deployToken");
            map.insert("type".into(), json!("combo"));
            map.insert("poolIds".into(), json!(pool_ids));
            map.insert("comboStrategy".into(), json!(strategy));
            map.insert("memberCount".into(), json!(member_count));
        }
        return pool;
    }
    let relay_type = relay_deploy::pool_relay_type(&pool);
    let has_deploy_token = pool
        .get("relayDeployConfig")
        .and_then(|c| c.get("token"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let can_redeploy = relay_deploy::can_redeploy(&pool);
    let update_available = relay_deploy::is_relay_outdated(&pool);
    let cfg_project = pool
        .get("relayDeployConfig")
        .and_then(|c| c.get("projectName"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let cfg_account = pool
        .get("relayDeployConfig")
        .and_then(|c| c.get("accountId"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let cfg_transport = pool
        .get("relayDeployConfig")
        .and_then(|c| c.get("transport"))
        .and_then(Value::as_str)
        .map(str::to_string);

    if let Some(map) = pool.as_object_mut() {
        map.remove("relaySecret");
        map.remove("relayDeployConfig");
        map.remove("deployToken");
        for field in ["proxyUrl", "url", "proxy"] {
            if let Some(raw) = map.get(field).and_then(Value::as_str).map(str::to_string) {
                let redacted = proxy::redact_proxy_url(&raw);
                map.insert(field.to_string(), json!(redacted));
            }
        }
        if let Some(kind) = relay_type {
            map.entry("type").or_insert_with(|| json!(kind));
            map.insert("hasDeployToken".into(), json!(has_deploy_token));
            map.insert("canRedeploy".into(), json!(can_redeploy));
            map.insert("relayUpdateAvailable".into(), json!(update_available));
            map.insert("relayLatestVersion".into(), json!(relay_deploy::RELAY_CODE_VERSION));
            if let Some(p) = cfg_project {
                map.entry("relayProjectName").or_insert_with(|| json!(p));
            }
            if let Some(a) = cfg_account {
                map.entry("relayAccountId").or_insert_with(|| json!(a));
            }
            if let Some(t) = cfg_transport {
                map.entry("relayTransport").or_insert_with(|| json!(t));
            }
        }
    }
    pool
}

fn count_bound_connections(connections: &[Value], pool_id: &str) -> usize {
    connections
        .iter()
        .filter(|c| {
            let pid = c
                .get("providerSpecificData")
                .and_then(|d| d.get("proxyPoolId"))
                .or_else(|| c.get("proxyPoolId"))
                .and_then(Value::as_str);
            pid == Some(pool_id)
        })
        .count()
}

pub async fn index(request: Request) -> laravel::Result<Json<Value>> {
    let q: std::collections::HashMap<String, String> = request
        .uri()
        .query()
        .map(|s| {
            url::form_urlencoded::parse(s.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let is_active_filter = q.get("isActive").map(String::as_str);
    let connections = provider_store::list().await.unwrap_or_default();

    let mut pools: Vec<Value> = store::list()
        .await?
        .into_iter()
        .filter(|p| match is_active_filter {
            Some("true") => p.get("isActive").and_then(Value::as_bool) != Some(false),
            Some("false") => p.get("isActive").and_then(Value::as_bool) == Some(false),
            _ => true,
        })
        .map(|mut p| {
            let id = p.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let count = count_bound_connections(&connections, &id);
            if let Some(map) = p.as_object_mut() {
                map.insert("boundConnectionCount".into(), json!(count));
            }
            p
        })
        .map(redact_pool)
        .collect();
    let _ = &mut pools;
    Ok(Json(json!({ "proxyPools": pools })))
}

async fn validate_and_normalize_combo(body: &mut Value, existing: Option<&Value>) -> Result<(), String> {
    let is_combo =
        body.get("type").and_then(Value::as_str) == Some("combo") || existing.is_some_and(proxy::is_combo_pool);
    if !is_combo {
        return Ok(());
    }
    let existing_id = existing.and_then(|e| e.get("id")).and_then(Value::as_str);
    if existing.is_none()
        && body
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err("Combo name is required".to_string());
    }

    let strategy_opt = body
        .get("comboStrategy")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string());
    if let Some(ref s) = strategy_opt
        && !matches!(
            s.as_str(),
            "fallback" | "round-robin" | "random" | "lowest-latency" | "nearest"
        )
    {
        return Err(format!("Unsupported comboStrategy: {s}"));
    }

    let should_validate_ids = existing.is_none() || body.get("poolIds").is_some();
    let normalized_ids = if should_validate_ids {
        let Some(raw_ids) = body.get("poolIds").and_then(Value::as_array) else {
            return Err("poolIds must be a non-empty array of proxy pool IDs".to_string());
        };
        let all_pools = store::list().await.map_err(|e| e.to_string())?;
        let mut deduped = Vec::new();
        for item in raw_ids {
            let Some(id) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                return Err("Every entry in poolIds must be a non-empty string".to_string());
            };
            if existing_id == Some(id) {
                return Err("A proxy combo cannot include itself".to_string());
            }
            let Some(member) = all_pools
                .iter()
                .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
            else {
                return Err(format!("Member proxy pool not found: {id}"));
            };
            if proxy::is_combo_pool(member) {
                return Err(format!("Nested proxy combos are not allowed: {id}"));
            }
            if !deduped.iter().any(|d: &String| d == id) {
                deduped.push(id.to_string());
            }
        }
        if deduped.is_empty() {
            return Err("poolIds must contain at least one proxy pool".to_string());
        }
        Some(deduped)
    } else {
        None
    };

    if let Some(map) = body.as_object_mut() {
        for key in [
            "proxyUrl",
            "url",
            "proxy",
            "vpnRotateUrl",
            "relaySecret",
            "relayDeployConfig",
            "deployToken",
        ] {
            map.remove(key);
        }
        map.insert("type".into(), json!("combo"));
        if let Some(ids) = normalized_ids {
            map.insert("poolIds".into(), json!(ids));
        }
        if existing.is_none() && strategy_opt.is_none() {
            map.insert("comboStrategy".into(), json!("fallback"));
        } else if let Some(s) = strategy_opt {
            map.insert("comboStrategy".into(), json!(s));
        }
    }
    Ok(())
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let mut body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Err(err) = validate_and_normalize_combo(&mut body, None).await {
        return Ok(Response::new(Json(json!({ "error": err }))).with_status(400));
    }
    if let Some(map) = body.as_object_mut() {
        map.remove("relaySecret");
        map.remove("relayDeployConfig");
        map.remove("deployToken");
        let missing_type = map
            .get("type")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty());
        if missing_type
            && let Some(raw_url) = map.get("proxyUrl").and_then(Value::as_str)
            && let Some(inferred) = proxy::infer_serverless_relay_type(raw_url)
        {
            map.insert("type".into(), json!(inferred));
        }
    }
    if let Some(id) = body.get("id").and_then(Value::as_str)
        && let Some(updated) = store::update(id, &body).await?
    {
        return Ok(Response::new(Json(json!({ "proxyPool": redact_pool(updated) }))));
    }
    let created = store::create(&body).await?;
    Ok(Response::new(Json(json!({ "proxyPool": redact_pool(created) }))).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match store::get(&id).await? {
        Some(pool) => Ok(Response::new(Json(redact_pool(pool)))),
        None => Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let mut body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(existing) = store::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404));
    };
    if let Err(err) = validate_and_normalize_combo(&mut body, Some(&existing)).await {
        return Ok(Response::new(Json(json!({ "error": err }))).with_status(400));
    }
    let should_redeploy = body.get("redeploy").and_then(Value::as_bool) == Some(true);

    if let Some(map) = body.as_object_mut() {
        map.remove("relaySecret");
        map.remove("relayDeployConfig");
        map.remove("redeploy");

        let deploy_token = map.remove("deployToken").and_then(|v| v.as_str().map(str::to_string));
        let clear_token = map.remove("clearDeployToken").and_then(|v| v.as_bool()) == Some(true);
        let project_name = map
            .get("relayProjectName")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string());
        let account_id = map
            .get("relayAccountId")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string());
        let transport = map
            .get("relayTransport")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string());

        let has_cfg_change = deploy_token.as_deref().is_some_and(|s| !s.trim().is_empty())
            || clear_token
            || project_name.is_some()
            || account_id.is_some()
            || transport.is_some();

        if has_cfg_change {
            let mut cfg = existing
                .get("relayDeployConfig")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(kind) = relay_deploy::pool_relay_type(&existing) {
                cfg.entry("provider").or_insert_with(|| json!(kind));
            }
            if clear_token {
                cfg.remove("token");
            } else if let Some(tok) = deploy_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                cfg.insert("token".into(), json!(tok));
            }
            if let Some(ref p) = project_name {
                cfg.insert("projectName".into(), json!(p));
            }
            if let Some(ref a) = account_id {
                cfg.insert("accountId".into(), json!(a));
            }
            if let Some(ref t) = transport {
                cfg.insert("transport".into(), json!(t));
            }
            map.insert("relayDeployConfig".into(), Value::Object(cfg));
        }
    }

    let Some(updated) = store::update(&id, &body).await? else {
        return Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404));
    };

    if should_redeploy {
        return match relay_deploy::redeploy_pool(&id, None).await {
            Ok(res) => {
                let mut pool_json = redact_pool(res.proxy_pool);
                if let Some(map) = pool_json.as_object_mut() {
                    map.insert("redeployed".into(), json!(true));
                    map.insert("deployUrl".into(), json!(res.deploy_url));
                }
                Ok(Response::new(Json(pool_json)))
            }
            Err(err) => Ok(Response::new(Json(json!({
                "error": err.message,
                "proxyPool": redact_pool(updated),
            })))
            .with_status(err.status)),
        };
    }

    Ok(Response::new(Json(redact_pool(updated))))
}

async fn clear_dangling_strategy_refs(deleted_ids: &[String]) {
    if deleted_ids.is_empty() {
        return;
    }
    let Ok(mut current) = crate::services::storage::settings::read().await else {
        return;
    };
    let mut changed = false;
    if let Some(strategies) = current.get_mut("providerStrategies").and_then(Value::as_object_mut) {
        let mut empty_keys = Vec::new();
        for (prov, entry) in strategies.iter_mut() {
            if let Some(obj) = entry.as_object_mut()
                && obj
                    .get("proxyPoolId")
                    .and_then(Value::as_str)
                    .is_some_and(|pid| deleted_ids.iter().any(|d| d == pid))
            {
                obj.remove("proxyPoolId");
                changed = true;
                if obj.is_empty() {
                    empty_keys.push(prov.clone());
                }
            }
        }
        for key in empty_keys {
            strategies.remove(&key);
        }
    }
    if changed {
        let _ = crate::services::storage::settings::write(&current).await;
    }
}

async fn prune_deleted_from_combos(deleted_ids: &[String]) {
    if deleted_ids.is_empty() {
        return;
    }
    let Ok(all_pools) = store::list().await else {
        return;
    };
    for pool in all_pools {
        if !proxy::is_combo_pool(&pool) {
            continue;
        }
        let Some(combo_id) = pool.get("id").and_then(Value::as_str) else {
            continue;
        };
        let current = proxy::combo_pool_ids(&pool);
        let filtered: Vec<String> = current
            .iter()
            .filter(|id| !deleted_ids.iter().any(|d| d == *id))
            .cloned()
            .collect();
        if filtered.len() != current.len() {
            let _ = store::update(combo_id, &json!({ "poolIds": filtered })).await;
        }
    }
}

pub async fn destroy(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let force = request
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|kv| kv == "force=true" || kv == "force=1"));
    if !force {
        let connections = provider_store::list().await.unwrap_or_default();
        let bound = count_bound_connections(&connections, &id);
        if bound > 0 {
            return Ok(Response::new(Json(json!({
                "error": "Proxy pool is still bound to connections",
                "boundConnectionCount": bound,
            })))
            .with_status(409));
        }
    }
    if store::delete(&id).await? {
        let deleted = std::slice::from_ref(&id);
        clear_dangling_strategy_refs(deleted).await;
        prune_deleted_from_combos(deleted).await;
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404))
    }
}

/// `POST /api/proxy-pools/bulk` — create multiple proxy pools at once.
pub async fn bulk(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let items = body
        .get("pools")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| body.as_array().cloned())
        .unwrap_or_default();
    let mut created = Vec::new();
    for mut item in items {
        if let Some(map) = item.as_object_mut() {
            let missing_type = map
                .get("type")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty());
            if missing_type
                && let Some(raw_url) = map.get("proxyUrl").and_then(Value::as_str)
                && let Some(inferred) = proxy::infer_serverless_relay_type(raw_url)
            {
                map.insert("type".into(), json!(inferred));
            }
        }
        if let Ok(record) = store::create(&item).await {
            created.push(redact_pool(record));
        }
    }
    Ok(Response::new(Json(json!({ "created": created, "count": created.len() }))).with_status(201))
}

pub async fn bulk_destroy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let is_all = body.get("all").and_then(Value::as_bool) == Some(true);
    let pools = store::list().await?;
    let ids: Vec<String> = if is_all {
        pools
            .iter()
            .filter_map(|pool| pool.get("id").and_then(Value::as_str).map(str::to_string))
            .collect()
    } else {
        body.get("ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    if ids.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "No proxy pools selected" }))).with_status(400));
    }
    let connections = provider_store::list().await.unwrap_or_default();
    let mut deleted_ids = Vec::new();
    let mut skipped_bound_count = 0usize;
    let mut bound_connections = 0usize;
    for id in ids {
        let bound = count_bound_connections(&connections, &id);
        if bound > 0 {
            skipped_bound_count += 1;
            bound_connections += bound;
            continue;
        }
        if store::delete(&id).await? {
            deleted_ids.push(id);
        }
    }
    let deleted_count = deleted_ids.len();
    clear_dangling_strategy_refs(&deleted_ids).await;
    prune_deleted_from_combos(&deleted_ids).await;
    if !is_all && deleted_count == 0 && skipped_bound_count > 0 {
        return Ok(Response::new(Json(json!({
            "error": "Selected proxy pools are still bound to connections",
            "boundConnectionCount": bound_connections,
            "deletedCount": 0,
            "skippedBoundCount": skipped_bound_count,
        })))
        .with_status(409));
    }
    Ok(Response::new(Json(json!({
        "deletedCount": deleted_count,
        "skippedBoundCount": skipped_bound_count,
    }))))
}

pub async fn netlify_deploy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let token = body.get("netlifyToken").and_then(Value::as_str).unwrap_or("").trim();
    if token.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "Netlify API token is required" }))).with_status(400));
    }
    let requested_name = body
        .get("projectName")
        .or_else(|| body.get("siteName"))
        .and_then(Value::as_str);
    match relay_deploy::deploy_netlify(token, requested_name, None, None, None).await {
        Ok(deployment) => Ok(Response::new(Json(json!({
            "proxyPool": redact_pool(deployment.proxy_pool),
            "deployUrl": deployment.deploy_url,
        })))
        .with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "error": error.message }))).with_status(error.status)),
    }
}

pub async fn vercel_deploy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let token = body.get("vercelToken").and_then(Value::as_str).unwrap_or("").trim();
    if token.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "Vercel API token is required" }))).with_status(400));
    }
    let project_name = body.get("projectName").and_then(Value::as_str);
    let transport = body.get("transport").and_then(Value::as_str);
    match relay_deploy::deploy_vercel(token, project_name, transport, None, None).await {
        Ok(deployment) => Ok(Response::new(Json(json!({
            "proxyPool": redact_pool(deployment.proxy_pool),
            "deployUrl": deployment.deploy_url,
        })))
        .with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "error": error.message }))).with_status(error.status)),
    }
}

pub async fn cloudflare_deploy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let account_id = body.get("accountId").and_then(Value::as_str).unwrap_or("").trim();
    if account_id.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "Cloudflare Account ID is required" }))).with_status(400));
    }
    let token = body.get("apiToken").and_then(Value::as_str).unwrap_or("").trim();
    if token.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "API token is required" }))).with_status(400));
    }
    let project_name = body.get("projectName").and_then(Value::as_str);
    match relay_deploy::deploy_cloudflare(account_id, token, project_name, None, None).await {
        Ok(deployment) => Ok(Response::new(Json(json!({
            "proxyPool": redact_pool(deployment.proxy_pool),
            "deployUrl": deployment.deploy_url,
        })))
        .with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "error": error.message }))).with_status(error.status)),
    }
}

/// `POST /api/proxy-pools/{id}/redeploy` — redeploy a serverless relay using saved credentials.
pub async fn redeploy(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let overrides = if body.as_object().is_some_and(|m| !m.is_empty()) {
        Some(&body)
    } else {
        None
    };
    match relay_deploy::redeploy_pool(&id, overrides).await {
        Ok(deployment) => Ok(Response::new(Json(json!({
            "ok": true,
            "proxyPool": redact_pool(deployment.proxy_pool),
            "deployUrl": deployment.deploy_url,
        })))),
        Err(error) => Ok(Response::new(Json(json!({
            "ok": false,
            "error": error.message,
        })))
        .with_status(error.status)),
    }
}

/// `POST /api/proxy-pools/redeploy-outdated` — redeploy all active outdated relays with saved keys.
pub async fn redeploy_outdated() -> laravel::Result<Json<Value>> {
    Ok(Json(relay_deploy::redeploy_outdated_pools().await))
}

/// `POST /api/proxy-pools/{id}/test` — test a stored proxy pool URL against an
/// upstream endpoint, verify its egress IP, and persist the test result.
pub async fn test(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(pool) = store::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Proxy pool not found" }))).with_status(404));
    };
    if proxy::is_combo_pool(&pool) {
        let target = body
            .get("targetUrl")
            .or_else(|| body.get("testUrl"))
            .or_else(|| body.get("target"))
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .map(str::to_string)
            .unwrap_or_else(|| {
                std::env::var("PROXY_TEST_URL")
                    .ok()
                    .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                    .unwrap_or_else(|| "https://google.com/".to_string())
            });
        if let Err(error) = proxy::validate_public_url(&target).await {
            return Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400));
        }
        let member_ids = proxy::combo_pool_ids(&pool);
        let all_pools = store::list().await.unwrap_or_default();
        let members: Vec<Value> = member_ids
            .iter()
            .filter_map(|mid| {
                all_pools
                    .iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == Some(mid.as_str()) && !proxy::is_combo_pool(p))
                    .cloned()
            })
            .collect();
        if members.is_empty() {
            return Ok(Response::new(Json(json!({
                "ok": false,
                "combo": true,
                "error": "Proxy combo has no valid member pools",
            }))));
        }
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
        let host_ip_hint = body.get("hostIp").and_then(Value::as_str).map(str::to_string);
        let tasks = members.into_iter().map(|member| {
            let sem = sem.clone();
            let target = target.clone();
            let host_ip_hint = host_ip_hint.clone();
            async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return json!({ "ok": false, "error": "Semaphore closed" });
                };
                let mid = member.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let mname = member.get("name").and_then(Value::as_str).unwrap_or(&mid).to_string();
                let Some(url) = proxy::pool_proxy_url(&member) else {
                    return json!({ "id": mid, "name": mname, "ok": false, "error": "No proxyUrl" });
                };
                let outcome = proxy::probe_relay_pool(&member, &url, &target, host_ip_hint.as_deref(), None).await;
                let patch = json!({
                    "testStatus": if outcome.ok { "active" } else { "error" },
                    "lastTestedAt": now_iso(),
                    "lastError": if outcome.ok { Value::Null } else { json!(outcome.error.clone().unwrap_or_else(|| "Proxy test failed".to_string())) },
                    "egressIp": outcome.egress_ip,
                    "egressChanged": outcome.egress_changed,
                    "lastLatencyMs": outcome.elapsed_ms,
                    "latencyMs": outcome.elapsed_ms,
                    "isActive": outcome.ok,
                });
                if outcome.ok {
                    proxy::record_proxy_latency(&mid, outcome.elapsed_ms);
                }
                let _ = store::update(&mid, &patch).await;
                json!({
                    "id": mid,
                    "name": mname,
                    "ok": outcome.ok,
                    "elapsedMs": outcome.elapsed_ms,
                    "egressIp": outcome.egress_ip,
                    "error": outcome.error,
                })
            }
        });
        let results = futures::future::join_all(tasks).await;
        let passed = results
            .iter()
            .filter(|r| r.get("ok").and_then(Value::as_bool) == Some(true))
            .count();
        let failed = results.len().saturating_sub(passed);
        let ok = passed > 0;
        let min_latency = results
            .iter()
            .filter(|r| r.get("ok").and_then(Value::as_bool) == Some(true))
            .filter_map(|r| r.get("elapsedMs").and_then(Value::as_i64))
            .min()
            .unwrap_or(0);
        let tested_at = now_iso();
        let err_msg = if ok {
            Value::Null
        } else {
            json!("All member pools failed health test")
        };
        let _ = store::update(
            &id,
            &json!({
                "testStatus": if ok { "active" } else { "error" },
                "lastTestedAt": tested_at,
                "lastError": err_msg,
                "lastLatencyMs": min_latency,
                "latencyMs": min_latency,
            }),
        )
        .await;
        return Ok(Response::new(Json(json!({
            "ok": ok,
            "combo": true,
            "passed": passed,
            "failed": failed,
            "total": results.len(),
            "elapsedMs": min_latency,
            "latencyMs": min_latency,
            "testedAt": tested_at,
            "error": err_msg,
            "members": results,
        }))));
    }
    let Some(url) = proxy::pool_proxy_url(&pool) else {
        return Ok(Response::new(Json(
            json!({ "ok": false, "error": "Proxy pool has no proxyUrl" }),
        )));
    };
    let target = body
        .get("targetUrl")
        .or_else(|| body.get("testUrl"))
        .or_else(|| body.get("target"))
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| {
            body.get("provider")
                .and_then(Value::as_str)
                .and_then(crate::services::gateway::providers::find)
                .and_then(crate::services::gateway::providers::base_url)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            std::env::var("PROXY_TEST_URL")
                .ok()
                .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                .unwrap_or_else(|| "https://google.com/".to_string())
        });
    let host_ip_hint = body.get("hostIp").and_then(Value::as_str);
    if let Err(error) = proxy::validate_public_url(&target).await {
        return Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400));
    }

    let outcome = proxy::probe_relay_pool(&pool, &url, &target, host_ip_hint, None).await;
    let tested_at = now_iso();
    let patch = json!({
        "testStatus": if outcome.ok { "active" } else { "error" },
        "lastTestedAt": tested_at,
        "lastError": if outcome.ok { Value::Null } else { json!(outcome.error.clone().unwrap_or_else(|| "Proxy test failed".to_string())) },
        "egressIp": outcome.egress_ip,
        "egressChanged": outcome.egress_changed,
        "lastLatencyMs": outcome.elapsed_ms,
        "latencyMs": outcome.elapsed_ms,
        "isActive": outcome.ok,
    });
    if outcome.ok {
        proxy::record_proxy_latency(&id, outcome.elapsed_ms);
    }
    let _ = store::update(&id, &patch).await;

    let pool_name = pool.get("name").and_then(Value::as_str).unwrap_or(&id);
    let level = if outcome.ok { "INFO" } else { "WARN" };
    crate::services::console_log::push(format!(
        "[{level}] [PROXY] TEST {pool_name} ({}) -> {} ({}ms) egress={} changed={}",
        proxy::redact_proxy_url(&url),
        outcome
            .status
            .map(|s| s.to_string())
            .unwrap_or_else(|| "ERR".to_string()),
        outcome.elapsed_ms,
        outcome.egress_ip.as_deref().unwrap_or("unknown"),
        outcome
            .egress_changed
            .map(|b| b.to_string())
            .unwrap_or_else(|| "null".to_string()),
    ));

    Ok(Response::new(Json(json!({
        "ok": outcome.ok,
        "target": target,
        "status": outcome.status,
        "statusText": outcome.status_text,
        "elapsedMs": outcome.elapsed_ms,
        "latencyMs": outcome.elapsed_ms,
        "egressIp": outcome.egress_ip,
        "egressIpError": outcome.egress_ip_error,
        "hostIp": outcome.host_ip,
        "egressChanged": outcome.egress_changed,
        "testedAt": tested_at,
        "error": outcome.error,
    }))))
}

/// `POST /api/proxy-pools/{id}/rotate` — manually trigger VPN exit rotation via `vpnRotateUrl`.
pub async fn rotate(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(pool) = store::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Proxy pool not found" }))).with_status(404));
    };
    if proxy::is_combo_pool(&pool) {
        return Ok(Response::new(Json(json!({
            "ok": false,
            "error": "Proxy combos rotate across member pools automatically; rotate individual VPN pools instead.",
        })))
        .with_status(400));
    }
    if !vpn_rotation::is_rotatable_pool(&pool) {
        return Ok(Response::new(Json(json!({
            "ok": false,
            "error": "Proxy pool has no vpnRotateUrl configured",
        })))
        .with_status(400));
    }
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("manual");
    let result = vpn_rotation::rotate_vpn_exit(&pool, reason).await;
    let pool_name = pool.get("name").and_then(Value::as_str).unwrap_or(&id);
    let level = if result.ok { "INFO" } else { "WARN" };
    crate::services::console_log::push(format!(
        "[{level}] [PROXY] VPN ROTATE {pool_name} -> ok={} oldIp={} newIp={} profile={}",
        result.ok,
        result.old_ip.as_deref().unwrap_or("-"),
        result.new_ip.as_deref().unwrap_or("-"),
        result.profile.as_deref().unwrap_or("-"),
    ));
    if result.ok {
        let mut patch = serde_json::Map::new();
        if let Some(ref ip) = result.new_ip {
            patch.insert("egressIp".into(), json!(ip));
        }
        if let Some(ref prof) = result.profile {
            patch.insert("vpnProfile".into(), json!(prof));
        }
        if let Some(ms) = result.latency_ms {
            patch.insert("lastLatencyMs".into(), json!(ms));
            patch.insert("latencyMs".into(), json!(ms));
            proxy::record_proxy_latency(&id, ms);
        }
        if !patch.is_empty() {
            let _ = store::update(&id, &Value::Object(patch)).await;
        }
    }
    let status = if result.ok { 200 } else { 502 };
    Ok(Response::new(Json(json!({
        "ok": result.ok,
        "fromCooldown": result.from_cooldown,
        "oldIp": result.old_ip,
        "newIp": result.new_ip,
        "profile": result.profile,
        "latencyMs": result.latency_ms,
        "error": result.error,
    })))
    .with_status(status))
}
