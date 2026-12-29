//! Cached live model catalog fetcher for all providers.
//!
//! Two-tier cache (in-memory + SQLite `kv` scope `"modelCatalog"`) with:
//! - Configurable fresh TTL (`MODEL_CATALOG_TTL_SECS`, default 6h)
//! - Stale-while-error fallback (`MODEL_CATALOG_STALE_SECS`, default 7d)
//! - Negative-cache backoff (`MODEL_CATALOG_ERROR_BACKOFF_SECS`, default 15m)
//! - Per-key single-flight lock so concurrent requests never stampede upstream
//! - Provider header reuse + proxy routing to avoid wasteful or bot-like traffic

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, Semaphore};

use crate::services::gateway::{providers, proxy};
use crate::services::storage::{kv, now_iso, providers as provider_store};

const KV_SCOPE: &str = "modelCatalog";
const DEFAULT_TTL_SECS: i64 = 6 * 60 * 60;
const DEFAULT_STALE_SECS: i64 = 7 * 24 * 60 * 60;
const DEFAULT_ERROR_BACKOFF_SECS: i64 = 15 * 60;
const MAX_SYNC_CONCURRENCY: usize = 4;

fn env_i64(key: &str, default: i64) -> i64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

fn ttl_secs() -> i64 {
    env_i64("MODEL_CATALOG_TTL_SECS", DEFAULT_TTL_SECS)
}

fn stale_secs() -> i64 {
    env_i64("MODEL_CATALOG_STALE_SECS", DEFAULT_STALE_SECS)
}

fn error_backoff_secs() -> i64 {
    env_i64("MODEL_CATALOG_ERROR_BACKOFF_SECS", DEFAULT_ERROR_BACKOFF_SECS)
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedCatalog {
    pub models: Vec<Value>,
    pub fetched_at: i64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CatalogResult {
    pub models: Vec<Value>,
    pub source: &'static str,
    pub cached: bool,
    pub stale: bool,
    pub fetched_at: Option<i64>,
    pub error: Option<String>,
}

fn mem_cache() -> &'static RwLock<HashMap<String, CachedCatalog>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedCatalog>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn flight_locks() -> &'static Mutex<HashMap<String, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn single_flight_lock(key: &str) -> Arc<Mutex<()>> {
    let mut map = flight_locks().lock().await;
    map.entry(key.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn is_fresh(entry: &CachedCatalog) -> bool {
    !entry.models.is_empty() && now_secs() - entry.fetched_at < ttl_secs()
}

fn is_within_stale(entry: &CachedCatalog) -> bool {
    !entry.models.is_empty() && now_secs() - entry.fetched_at < stale_secs()
}

fn is_in_error_backoff(entry: &CachedCatalog) -> bool {
    entry
        .error_at
        .is_some_and(|at| now_secs() - at < error_backoff_secs())
}

async fn read_cache(key: &str) -> Option<CachedCatalog> {
    if let Some(entry) = mem_cache().read().await.get(key).cloned() {
        return Some(entry);
    }
    let stored = kv::get(KV_SCOPE, key).await.ok().flatten()?;
    let entry: CachedCatalog = serde_json::from_value(stored).ok()?;
    mem_cache().write().await.insert(key.to_string(), entry.clone());
    Some(entry)
}

async fn write_cache(key: &str, entry: &CachedCatalog) {
    mem_cache().write().await.insert(key.to_string(), entry.clone());
    if let Ok(val) = serde_json::to_value(entry) {
        let _ = kv::put(KV_SCOPE, key, &val).await;
    }
}

/// Non-blocking snapshot of all cached provider catalogs (memory only).
pub async fn cached_provider_models(provider_id: &str) -> Option<Vec<Value>> {
    let key = format!("provider:{provider_id}");
    read_cache(&key)
        .await
        .filter(|e| !e.models.is_empty())
        .map(|e| e.models)
}

/// Store a provider's model list directly in memory and SQLite `kv` cache.
pub async fn put_provider_cache(provider_id: &str, models: Vec<Value>) {
    let key = format!("provider:{provider_id}");
    write_cache(
        &key,
        &CachedCatalog {
            models,
            fetched_at: now_secs(),
            error: None,
            error_at: None,
        },
    )
    .await;
}

/// Build the OpenAI `/v1/models` payload from cached live catalogs (falling back to registry seed).
pub async fn openai_model_list(kind: Option<&str>) -> Vec<Value> {
    let mut out = Vec::new();
    for entry in providers::all() {
        let alias = providers::alias_of(entry);
        for model in models_or_seed(entry).await {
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
                "music" => "music",
                _ => "llm",
            };
            if let Some(filter) = kind {
                if normalized != filter {
                    continue;
                }
            } else if normalized != "llm" {
                continue;
            }
            out.push(json!({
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

/// Return cached live models for a provider if available, otherwise fall back to registry seed.
pub async fn models_or_seed(entry: &Value) -> Vec<Value> {
    let id = providers::id_of(entry);
    if !id.is_empty()
        && let Some(models) = cached_provider_models(id).await
    {
        return models;
    }
    providers::models(entry).to_vec()
}

/// Derive a `/models` endpoint URL from a provider entry and optional connection override.
pub fn derive_models_url(entry: Option<&Value>, connection: Option<&Value>) -> Option<(String, String, bool)> {
    // 1. Public modelsFetcher config wins (shared across accounts, no secret needed).
    if let Some(mf) = entry.and_then(|e| e.get("modelsFetcher"))
        && let Some(url) = mf.get("url").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
    {
        let kind = mf.get("type").and_then(Value::as_str).unwrap_or("openai").to_string();
        return Some((url.to_string(), kind, false));
    }

    // 2. Explicit connection/entry modelsUrl override.
    if let Some(url) = connection
        .and_then(|c| {
            c.get("modelsUrl").and_then(Value::as_str).or_else(|| {
                c.get("providerSpecificData")
                    .and_then(|d| d.get("modelsUrl"))
                    .and_then(Value::as_str)
            })
        })
        .filter(|s| !s.trim().is_empty())
    {
        return Some((url.to_string(), "openai".to_string(), true));
    }

    // 3. Derive from baseUrl.
    let base = connection
        .and_then(|c| {
            c.get("baseUrl").and_then(Value::as_str).or_else(|| {
                c.get("providerSpecificData")
                    .and_then(|d| d.get("baseUrl").or_else(|| d.get("inferenceBaseUrl")))
                    .and_then(Value::as_str)
            })
        })
        .or_else(|| entry.and_then(providers::base_url))?
        .trim()
        .trim_end_matches('/');

    if base.is_empty() || base.contains('{') {
        return None;
    }

    for suffix in [
        "/chat/completions",
        "/completions",
        "/messages",
        "/responses",
        "/embeddings",
        "/images/generations",
        "/audio/speech",
        "/audio/transcriptions",
    ] {
        if let Some(prefix) = base.strip_suffix(suffix) {
            return Some((format!("{prefix}/models"), "openai".to_string(), true));
        }
    }

    if base.ends_with("/v1") || base.ends_with("/v2") || base.ends_with("/v3") || base.ends_with("/openai") {
        return Some((format!("{base}/models"), "openai".to_string(), true));
    }

    None
}

fn build_http_client(proxy_url: Option<&str>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(15));
    if let Some(p_url) = proxy_url
        && let Ok(p) = reqwest::Proxy::all(p_url)
    {
        builder = builder.proxy(p);
    }
    builder.build().unwrap_or_default()
}

fn build_headers(entry: Option<&Value>, connection: Option<&Value>, needs_auth: bool) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    // Cloudflare-fronted catalogs (e.g. Nous Research) return 403 when User-Agent is absent.
    headers.insert(USER_AGENT, HeaderValue::from_static("9router/1.0"));

    if let Some(map) = entry
        .and_then(|e| e.get("transport"))
        .and_then(|t| t.get("headers"))
        .and_then(Value::as_object)
    {
        for (k, v) in map {
            if let Some(s) = v.as_str()
                && let (Ok(name), Ok(val)) = (HeaderName::try_from(k.as_str()), HeaderValue::from_str(s))
            {
                headers.insert(name, val);
            }
        }
    }

    if needs_auth
        && let Some(conn) = connection
        && let Some(secret) = conn
            .get("apiKey")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                conn.get("accessToken")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
    {
        let auth_header = entry
            .and_then(|e| e.get("transport"))
            .and_then(|t| t.get("auth"))
            .and_then(|a| a.get("header"))
            .and_then(Value::as_str)
            .unwrap_or("Authorization");
        let scheme = entry
            .and_then(|e| e.get("transport"))
            .and_then(|t| t.get("auth"))
            .and_then(|a| a.get("scheme"))
            .and_then(Value::as_str)
            .unwrap_or("bearer");

        let value = if scheme.eq_ignore_ascii_case("bearer") && auth_header.eq_ignore_ascii_case("authorization") {
            format!("Bearer {secret}")
        } else {
            secret.to_string()
        };
        if let (Ok(name), Ok(val)) = (HeaderName::try_from(auth_header), HeaderValue::from_str(&value)) {
            headers.insert(name, val);
        } else if let Ok(val) = HeaderValue::from_str(&format!("Bearer {secret}")) {
            headers.insert(AUTHORIZATION, val);
        }
    }

    headers
}

fn is_zero_price(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok() == Some(0.0),
        _ => false,
    }
}

fn is_model_free(item: &Value) -> bool {
    let id = item.get("id").and_then(Value::as_str).unwrap_or("");
    if id.ends_with(":free") || item.get("isFree").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if let Some(pricing) = item.get("pricing").and_then(Value::as_object) {
        return is_zero_price(pricing.get("prompt")) && is_zero_price(pricing.get("completion"));
    }
    false
}

fn is_text_capable(item: &Value) -> bool {
    match item
        .get("architecture")
        .and_then(|a| a.get("output_modalities"))
        .and_then(Value::as_array)
    {
        Some(mods) if !mods.is_empty() => mods.iter().any(|m| m.as_str() == Some("text")),
        _ => true,
    }
}

/// Normalize an upstream `/models` payload into 9Router model entries.
pub fn parse_models_payload(payload: &Value, kind: &str) -> Vec<Value> {
    let raw = payload
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| payload.get("models").and_then(Value::as_array))
        .or_else(|| payload.get("results").and_then(Value::as_array))
        .or_else(|| payload.as_array());
    let Some(items) = raw else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in items {
        let Some(id) = item
            .get("id")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let keep = match kind {
            "nous-free" => is_text_capable(item) && is_model_free(item),
            "openrouter-free" => is_model_free(item),
            "airforce-free" | "opencode-free"
                if item.get("pricing").is_some() || item.get("isFree").is_some() || id.ends_with(":free") =>
            {
                is_model_free(item)
            }
            _ => true,
        };
        if !keep {
            continue;
        }

        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id);
        let mut model = json!({
            "id": id,
            "name": name,
        });
        if let Some(obj) = model.as_object_mut() {
            if let Some(ctx) = item
                .get("context_length")
                .or_else(|| item.get("contextLength"))
                .or_else(|| item.get("top_provider").and_then(|tp| tp.get("context_length")))
                .and_then(Value::as_i64)
                .filter(|&v| v > 0)
            {
                obj.insert("contextLength".into(), json!(ctx));
            }
            if let Some(max_out) = item
                .get("max_output_tokens")
                .or_else(|| item.get("maxOutputTokens"))
                .or_else(|| item.get("top_provider").and_then(|tp| tp.get("max_completion_tokens")))
                .and_then(Value::as_i64)
                .filter(|&v| v > 0)
            {
                obj.insert("maxOutputTokens".into(), json!(max_out));
            }
            if let Some(pricing) = item.get("pricing")
                && !pricing.is_null()
            {
                obj.insert("pricing".into(), pricing.clone());
            }
        }
        out.push(model);
    }
    out
}

async fn fetch_and_cache(
    cache_key: &str,
    url: &str,
    kind: &str,
    headers: HeaderMap,
    proxy_url: Option<&str>,
    force: bool,
) -> CatalogResult {
    // Fast path without taking single-flight lock.
    if !force
        && let Some(cached) = read_cache(cache_key).await
    {
        if is_fresh(&cached) {
            return CatalogResult {
                models: cached.models,
                source: "cache",
                cached: true,
                stale: false,
                fetched_at: Some(cached.fetched_at),
                error: None,
            };
        }
        if is_in_error_backoff(&cached) && is_within_stale(&cached) {
            return CatalogResult {
                models: cached.models,
                source: "cache",
                cached: true,
                stale: true,
                fetched_at: Some(cached.fetched_at),
                error: cached.error,
            };
        }
    }

    let lock = single_flight_lock(cache_key).await;
    let _guard = lock.lock().await;

    // Re-check after acquiring lock in case another caller just refreshed it.
    let existing = read_cache(cache_key).await;
    if !force
        && let Some(cached) = existing.as_ref()
    {
        if is_fresh(cached) {
            return CatalogResult {
                models: cached.models.clone(),
                source: "cache",
                cached: true,
                stale: false,
                fetched_at: Some(cached.fetched_at),
                error: None,
            };
        }
        if is_in_error_backoff(cached) {
            return CatalogResult {
                models: if is_within_stale(cached) {
                    cached.models.clone()
                } else {
                    Vec::new()
                },
                source: "cache",
                cached: true,
                stale: !cached.models.is_empty(),
                fetched_at: Some(cached.fetched_at),
                error: cached.error.clone(),
            };
        }
    }

    let client = build_http_client(proxy_url);
    let fetch_res = async {
        let resp = client
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| format!("Models request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Models endpoint returned HTTP {}", resp.status().as_u16()));
        }
        let payload: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid models JSON: {e}"))?;
        let models = parse_models_payload(&payload, kind);
        if models.is_empty() {
            return Err("Models endpoint returned an empty list".to_string());
        }
        Ok(models)
    }
    .await;

    match fetch_res {
        Ok(models) => {
            let now = now_secs();
            let entry = CachedCatalog {
                models: models.clone(),
                fetched_at: now,
                error: None,
                error_at: None,
            };
            write_cache(cache_key, &entry).await;
            CatalogResult {
                models,
                source: "live",
                cached: false,
                stale: false,
                fetched_at: Some(now),
                error: None,
            }
        }
        Err(err) => {
            let now = now_secs();
            let stale_models = existing
                .as_ref()
                .filter(|c| is_within_stale(c))
                .map(|c| c.models.clone())
                .unwrap_or_default();
            let prev_fetched_at = existing.as_ref().map(|c| c.fetched_at).unwrap_or(0);
            let entry = CachedCatalog {
                models: stale_models.clone(),
                fetched_at: prev_fetched_at,
                error: Some(err.clone()),
                error_at: Some(now),
            };
            write_cache(cache_key, &entry).await;
            CatalogResult {
                models: stale_models.clone(),
                source: if stale_models.is_empty() { "error" } else { "stale" },
                cached: !stale_models.is_empty(),
                stale: !stale_models.is_empty(),
                fetched_at: (prev_fetched_at > 0).then_some(prev_fetched_at),
                error: Some(err),
            }
        }
    }
}

/// Fetch & cache a public suggested-models URL (SSRF-protected).
pub async fn fetch_suggested_url(url: &str, kind: &str, force: bool) -> CatalogResult {
    if !url.starts_with("https://")
        && !(std::env::var("APP_ENV").as_deref() == Ok("testing")
            && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")))
    {
        return CatalogResult {
            models: Vec::new(),
            source: "error",
            cached: false,
            stale: false,
            fetched_at: None,
            error: Some("Suggested models URL must use HTTPS".to_string()),
        };
    }
    if std::env::var("APP_ENV").as_deref() != Ok("testing")
        && let Err(err) = proxy::validate_public_url(url).await
    {
        return CatalogResult {
            models: Vec::new(),
            source: "error",
            cached: false,
            stale: false,
            fetched_at: None,
            error: Some(err),
        };
    }
    let key = format!("url:{url}|{kind}");
    let headers = build_headers(None, None, false);
    fetch_and_cache(&key, url, kind, headers, None, force).await
}

/// Fetch & cache live models for a specific stored connection (falls back to registry seed if no endpoint works).
pub async fn get_models_for_connection(connection: &Value, force: bool) -> CatalogResult {
    let provider_id = connection.get("provider").and_then(Value::as_str).unwrap_or("");
    let entry = providers::find(provider_id);
    let canonical_id = entry.map(providers::id_of).unwrap_or(provider_id);

    let Some((url, kind, needs_auth)) = derive_models_url(entry, Some(connection)) else {
        let seed = entry.map(|e| providers::models(e).to_vec()).unwrap_or_default();
        return CatalogResult {
            models: seed,
            source: "seed",
            cached: false,
            stale: false,
            fetched_at: None,
            error: None,
        };
    };

    let cache_key = if needs_auth {
        let cid = connection.get("id").and_then(Value::as_str).unwrap_or(canonical_id);
        format!("provider:{canonical_id}:conn:{cid}")
    } else {
        format!("provider:{canonical_id}")
    };

    let proxy_url = proxy::resolve_proxy_for_request(canonical_id, Some(connection), Some(&url), &[])
        .await
        .map(|r| r.url);
    let headers = build_headers(entry, Some(connection), needs_auth);
    let mut res = fetch_and_cache(&cache_key, &url, &kind, headers, proxy_url.as_deref(), force).await;

    // Also mirror successful connection-level fetch under the shared provider key when empty/stale.
    if res.source == "live" && !res.models.is_empty() && needs_auth {
        let shared_key = format!("provider:{canonical_id}");
        if let Some(fetched_at) = res.fetched_at {
            write_cache(
                &shared_key,
                &CachedCatalog {
                    models: res.models.clone(),
                    fetched_at,
                    error: None,
                    error_at: None,
                },
            )
            .await;
        }
    }

    if res.models.is_empty()
        && let Some(e) = entry
    {
        let seed = providers::models(e).to_vec();
        if !seed.is_empty() {
            res.models = seed;
            res.source = "seed";
        }
    }
    res
}

/// Gently sync all public `modelsFetcher` providers and active connected providers.
pub async fn sync_all(force: bool) -> Value {
    let entries = providers::all();
    let connections = provider_store::list().await.unwrap_or_default();
    let mut tasks: Vec<(String, Option<&'static Value>, Option<Value>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for entry in entries {
        if entry.get("modelsFetcher").is_some() {
            let id = providers::id_of(entry).to_string();
            if seen.insert(id.clone()) {
                tasks.push((id, Some(entry), None));
            }
        }
    }

    for conn in connections {
        if conn.get("isActive").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let pid = conn.get("provider").and_then(Value::as_str).unwrap_or("").to_string();
        if pid.is_empty() || !seen.insert(pid.clone()) {
            continue;
        }
        let entry = providers::find(&pid);
        if derive_models_url(entry, Some(&conn)).is_some() {
            tasks.push((pid, entry, Some(conn)));
        }
    }

    let sem = Arc::new(Semaphore::new(MAX_SYNC_CONCURRENCY));
    let mut handles = Vec::with_capacity(tasks.len());
    for (id, entry, conn) in tasks {
        let permit = sem.clone().acquire_owned().await;
        handles.push(laravel::task::spawn(async move {
            let _permit = permit;
            let res = if let Some(c) = conn {
                get_models_for_connection(&c, force).await
            } else if let Some(e) = entry
                && let Some((url, kind, _)) = derive_models_url(Some(e), None)
            {
                let key = format!("provider:{id}");
                let headers = build_headers(Some(e), None, false);
                fetch_and_cache(&key, &url, &kind, headers, None, force).await
            } else {
                CatalogResult {
                    models: Vec::new(),
                    source: "skipped",
                    cached: false,
                    stale: false,
                    fetched_at: None,
                    error: None,
                }
            };
            (id, res)
        }));
    }

    let mut synced = 0usize;
    let mut cached = 0usize;
    let mut failed = 0usize;
    let mut total_models = 0usize;
    let mut errors = serde_json::Map::new();
    for handle in handles {
        if let Ok((id, res)) = handle.await {
            total_models += res.models.len();
            match res.source {
                "live" => synced += 1,
                "cache" | "stale" => cached += 1,
                "error" => {
                    failed += 1;
                    if let Some(e) = res.error {
                        errors.insert(id, json!(e));
                    }
                }
                _ => {}
            }
        }
    }

    let snapshot = json!({
        "providers": entries.len(),
        "synced": synced,
        "cached": cached,
        "failed": failed,
        "models": total_models,
        "errors": errors,
        "syncedAt": now_iso(),
    });
    let _ = kv::put("meta", "catalog_sync", &snapshot).await;
    snapshot
}
