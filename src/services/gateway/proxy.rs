//! Unified proxy resolution, credential-safe URL redaction, and egress-IP probing
//! for gateway requests, OAuth refreshes, quota fetches, and proxy-pool tests.

use std::collections::HashMap;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::services::storage::{proxy_pools, settings};

pub const DEFAULT_FASTVPN_RELAY_POOL_ID: &str = "fastvpn-relay";
pub const DEFAULT_FASTVPN_RELAY_POOL_NAME: &str = "fastvpnrelay";
pub const DEFAULT_PROXY_URL: &str = "https://relay.asepharyana.my.id:18443";
pub const DEFAULT_VPN_ROTATE_URL: &str = "https://relay.asepharyana.my.id/api/rotate";
pub const DEFAULT_NO_PROXY: &str = "127.0.0.1,localhost,::1";

pub const EGRESS_PROBE_URL: &str = "https://api.ipify.org?format=json";
pub const EGRESS_PROBE_FALLBACK_URL: &str = "https://httpbin.org/ip";
const DEFAULT_TEST_TIMEOUT_SECS: u64 = 8;
const EGRESS_TIMEOUT_SECS: u64 = 6;

fn parse_optional_env_url(name: &str, default: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Some(default.to_string())
            } else if matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "none" | "off" | "false" | "0" | "direct"
            ) {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Err(_) => Some(default.to_string()),
    }
}

pub fn configured_default_proxy_url() -> Option<String> {
    parse_optional_env_url("DEFAULT_PROXY_URL", DEFAULT_PROXY_URL)
}

pub fn configured_default_vpn_rotate_url() -> Option<String> {
    parse_optional_env_url("DEFAULT_VPN_ROTATE_URL", DEFAULT_VPN_ROTATE_URL)
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

fn default_egress_urls() -> [String; 2] {
    let primary = std::env::var("EGRESS_PROBE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| EGRESS_PROBE_URL.to_string());
    let fallback = std::env::var("EGRESS_PROBE_FALLBACK_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| EGRESS_PROBE_FALLBACK_URL.to_string());
    [primary, fallback]
}

fn pool_latencies() -> &'static Mutex<HashMap<String, f64>> {
    static MAP: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn blocked_pools() -> &'static Mutex<HashMap<String, HashMap<String, Instant>>> {
    static MAP: OnceLock<Mutex<HashMap<String, HashMap<String, Instant>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rr_cursors() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record a measured latency sample (ms) for a proxy pool using an EWMA.
pub fn record_proxy_latency(pool_id: &str, latency_ms: i64) {
    if pool_id.is_empty() || latency_ms <= 0 {
        return;
    }
    let sample = latency_ms as f64;
    let mut guard = pool_latencies().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(pool_id.to_string())
        .and_modify(|prev| *prev = 0.7 * *prev + 0.3 * sample)
        .or_insert(sample);
}

/// Temporarily park a proxy pool for `provider_id` after a limit/error.
pub fn mark_proxy_unhealthy(provider_id: &str, pool_id: &str, cooldown: Duration) {
    if provider_id.is_empty() || pool_id.is_empty() {
        return;
    }
    if cooldown.is_zero() {
        mark_proxy_healthy(provider_id, pool_id);
        return;
    }
    {
        let mut guard = blocked_pools().lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(provider_id.to_string())
            .or_default()
            .insert(pool_id.to_string(), Instant::now() + cooldown);
    }
}

/// Clear any active cooldown for `pool_id` on `provider_id`.
pub fn mark_proxy_healthy(provider_id: &str, pool_id: &str) {
    if provider_id.is_empty() || pool_id.is_empty() {
        return;
    }
    let mut guard = blocked_pools().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = guard.get_mut(provider_id) {
        m.remove(pool_id);
    }
}

/// Test hook: clear in-memory latency, health, and round-robin proxy state.
pub fn reset_proxy_routing_state() {
    pool_latencies().lock().unwrap_or_else(|e| e.into_inner()).clear();
    blocked_pools().lock().unwrap_or_else(|e| e.into_inner()).clear();
    rr_cursors().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Return the effective measured latency (ms) for a pool: live EWMA first,
/// falling back to persisted `lastLatencyMs` / `latencyMs`.
pub fn effective_pool_latency_ms(pool: &Value) -> Option<f64> {
    if let Some(id) = pool.get("id").and_then(Value::as_str)
        && let Some(&ewma) = pool_latencies().lock().unwrap_or_else(|e| e.into_inner()).get(id)
        && ewma.is_finite()
        && ewma > 0.0
    {
        return Some(ewma);
    }
    pool.get("lastLatencyMs")
        .or_else(|| pool.get("latencyMs"))
        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)))
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn tokenize_region_words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Geographic proximity tier relative to Indonesia / SEA (0 = nearest, 3 = far/unknown).
pub fn region_proximity_rank(pool: &Value) -> u8 {
    // Explicit region/location/country fields accept 2-letter codes safely.
    for field in ["region", "location", "country"] {
        if let Some(raw) = pool.get(field).and_then(Value::as_str) {
            for tok in tokenize_region_words(raw) {
                match tok.as_str() {
                    "id" | "indonesia" | "jakarta" | "jkt" | "sg" | "sgp" | "singapore" | "my" | "malaysia"
                    | "kuala" | "kul" => return 0,
                    "th" | "thailand" | "bangkok" | "vn" | "vietnam" | "hanoi" | "hcm" | "ph" | "philippines"
                    | "manila" | "hk" | "hongkong" | "hong" | "tw" | "taiwan" | "taipei" => return 1,
                    "jp" | "japan" | "tokyo" | "osaka" | "kr" | "korea" | "seoul" | "in" | "india" | "mumbai"
                    | "au" | "australia" | "sydney" | "perth" => return 2,
                    _ => {}
                }
            }
        }
    }

    // For name/id/vpnProfile, check word tokens. Skip ambiguous bare `"id"` so `"pool-id-1"` is not Indonesia.
    let mut best = 3u8;
    for field in ["name", "id", "vpnProfile"] {
        if let Some(raw) = pool.get(field).and_then(Value::as_str) {
            let tokens = tokenize_region_words(raw);
            let is_id_field = field == "id";
            for tok in &tokens {
                let tier = match tok.as_str() {
                    "indonesia" | "jakarta" | "jkt" | "sg" | "sgp" | "singapore" | "my" | "malaysia" | "kuala"
                    | "kul" => 0,
                    "id" if !is_id_field => 0,
                    "th" | "thailand" | "bangkok" | "vn" | "vietnam" | "hanoi" | "hcm" | "ph" | "philippines"
                    | "manila" | "hk" | "hongkong" | "hong" | "tw" | "taiwan" | "taipei" => 1,
                    "jp" | "japan" | "tokyo" | "osaka" | "kr" | "korea" | "seoul" | "in" | "india" | "mumbai"
                    | "au" | "australia" | "sydney" | "perth" => 2,
                    _ => 3,
                };
                best = best.min(tier);
            }
        }
    }
    best
}

/// Rank proxy pools by lowest measured latency first, then nearest region tier,
/// then `createdAt` and `id` for deterministic tie-breaking.
pub fn rank_pools_by_latency(pools: &mut [Value]) {
    pools.sort_by(|a, b| {
        let la = effective_pool_latency_ms(a);
        let lb = effective_pool_latency_ms(b);
        match (la, lb) {
            (Some(x), Some(y)) => {
                let ord = x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal);
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), None) => return std::cmp::Ordering::Less,
            (None, Some(_)) => return std::cmp::Ordering::Greater,
            (None, None) => {}
        }
        let ra = region_proximity_rank(a);
        let rb = region_proximity_rank(b);
        if ra != rb {
            return ra.cmp(&rb);
        }
        let ca = a.get("createdAt").and_then(Value::as_str).unwrap_or("");
        let cb = b.get("createdAt").and_then(Value::as_str).unwrap_or("");
        ca.cmp(cb).then_with(|| {
            let ia = a.get("id").and_then(Value::as_str).unwrap_or("");
            let ib = b.get("id").and_then(Value::as_str).unwrap_or("");
            ia.cmp(ib)
        })
    });
}

#[derive(Clone, Debug)]
pub struct ProxyResolution {
    pub url: String,
    pub pool_id: Option<String>,
    pub pool_name: Option<String>,
    pub pool: Option<Value>,
    pub strict_proxy: bool,
    pub source: &'static str,
}

#[derive(Clone, Debug)]
pub struct ProxyProbeOutcome {
    pub ok: bool,
    pub status: Option<u16>,
    pub status_text: Option<String>,
    pub elapsed_ms: i64,
    pub error: Option<String>,
    pub egress_ip: Option<String>,
    pub egress_ip_error: Option<String>,
    pub host_ip: Option<String>,
    pub egress_changed: Option<bool>,
}

/// Extract a proxy URL from a stored pool record (`proxyUrl`, `url`, or `proxy`).
pub fn pool_proxy_url(pool: &Value) -> Option<String> {
    pool.get("proxyUrl")
        .or_else(|| pool.get("url"))
        .or_else(|| pool.get("proxy"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Strip embedded `user:pass@` credentials from a proxy URL before logging.
pub fn redact_proxy_url(raw: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(raw.trim()) else {
        return raw.trim().to_string();
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
    }
    parsed.to_string()
}

/// Return true if `target_url`'s host matches any comma-separated `no_proxy` entry.
pub fn should_bypass_no_proxy(target_url: &str, no_proxy: &str) -> bool {
    let trimmed = no_proxy.trim();
    if trimmed.is_empty() {
        return false;
    }
    let host = url::Url::parse(target_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .map(|h| {
            h.strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(&h)
                .to_string()
        })
        .unwrap_or_default();
    if host.is_empty() {
        return false;
    }
    for entry in trimmed.split(',').map(|s| s.trim().to_ascii_lowercase()) {
        if entry.is_empty() {
            continue;
        }
        if entry == "*" {
            return true;
        }
        let pattern = if let Some(rest) = entry.strip_prefix('[') {
            rest.split(']').next().unwrap_or(rest)
        } else if entry.matches(':').count() > 1 {
            entry.as_str()
        } else {
            entry.split(':').next().unwrap_or(&entry)
        };
        let bare = pattern.trim_start_matches('.');
        if host == bare || host.ends_with(&format!(".{bare}")) {
            return true;
        }
    }
    false
}

fn is_loopback_host(host: &str) -> bool {
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
        .to_ascii_lowercase();
    matches!(unbracketed.as_str(), "127.0.0.1" | "localhost" | "::1")
}

pub fn is_legacy_namecheap_proxy_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    is_loopback_host(host) && parsed.port_or_known_default() == Some(18888)
}

pub fn is_legacy_namecheap_rotate_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    is_loopback_host(host) && parsed.port_or_known_default() == Some(18889)
}

pub fn is_legacy_namecheap_pool(pool: &Value) -> bool {
    let proxy_url = pool_proxy_url(pool);
    if proxy_url.as_deref().is_some_and(is_legacy_namecheap_proxy_url) {
        return true;
    }
    if pool
        .get("vpnRotateUrl")
        .and_then(Value::as_str)
        .is_some_and(is_legacy_namecheap_rotate_url)
    {
        return true;
    }
    let id_lower = pool
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let name_lower = pool
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if id_lower.contains("namecheap") || name_lower.contains("namecheap") {
        return true;
    }
    let is_old_fastvpn = (id_lower.contains("fastvpn") || name_lower.contains("fastvpn"))
        && !id_lower.contains("fastvpnrelay")
        && !name_lower.contains("fastvpnrelay");
    is_old_fastvpn
        && !proxy_url
            .as_deref()
            .is_some_and(|u| u.contains("relay.asepharyana.my.id"))
}

#[derive(Clone, Debug, Default)]
pub struct ProxyMigrationReport {
    pub migrated_pools: usize,
    pub seeded_default_pool: bool,
    pub migrated_outbound_setting: bool,
    pub default_pool_id: Option<String>,
}

/// Migrate legacy local Namecheap FastVPN proxy pools (`:18888` / `:18889/rotate`)
/// and outbound proxy settings to `fastvpnrelay`, and ensure a default pool exists.
pub async fn migrate_legacy_namecheap_proxies() -> laravel::Result<ProxyMigrationReport> {
    let target_proxy_url = configured_default_proxy_url().unwrap_or_else(|| DEFAULT_PROXY_URL.to_string());
    let target_rotate_url = configured_default_vpn_rotate_url().unwrap_or_else(|| DEFAULT_VPN_ROTATE_URL.to_string());
    let mut report = ProxyMigrationReport::default();

    let existing_pools = proxy_pools::list().await?;
    for pool in existing_pools {
        if !is_legacy_namecheap_pool(&pool) {
            continue;
        }
        let Some(id) = pool.get("id").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        let mut data = pool.clone();
        if let Some(map) = data.as_object_mut() {
            for key in [
                "id",
                "isActive",
                "testStatus",
                "createdAt",
                "updatedAt",
                "url",
                "proxy",
                "lastError",
            ] {
                map.remove(key);
            }
            map.insert("proxyUrl".into(), serde_json::json!(target_proxy_url));
            map.insert("vpnRotateUrl".into(), serde_json::json!(target_rotate_url));
            map.insert("type".into(), serde_json::json!("https"));
            let no_proxy_empty = map
                .get("noProxy")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty());
            if no_proxy_empty {
                map.insert("noProxy".into(), serde_json::json!(DEFAULT_NO_PROXY));
            }
            let current_name = map
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if current_name.is_empty() || current_name.contains("namecheap") || current_name == "fastvpn" {
                map.insert("name".into(), serde_json::json!(DEFAULT_FASTVPN_RELAY_POOL_NAME));
            }
            if report.default_pool_id.is_none() {
                map.insert("isDefault".into(), serde_json::json!(true));
                report.default_pool_id = Some(id.clone());
            }
        }
        let data_raw = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_string());
        let now = crate::services::storage::now_iso();
        laravel::db::query!(
            "UPDATE proxyPools SET isActive = 1, testStatus = 'untested', data = {data_raw}, updatedAt = {now} WHERE id = {id}"
        )
        .update()
        .await?;
        report.migrated_pools += 1;
    }

    let after_pools = proxy_pools::list().await?;
    if let Some(existing_default) = after_pools
        .iter()
        .find(|p| p.get("isDefault").and_then(Value::as_bool) == Some(true))
    {
        report.default_pool_id = existing_default.get("id").and_then(Value::as_str).map(str::to_string);
    } else if let Some(matching) = after_pools.iter().find(|p| {
        p.get("id").and_then(Value::as_str) == Some(DEFAULT_FASTVPN_RELAY_POOL_ID)
            || pool_proxy_url(p).as_deref() == Some(target_proxy_url.as_str())
    }) {
        if let Some(id) = matching.get("id").and_then(Value::as_str) {
            proxy_pools::update(id, &serde_json::json!({ "isDefault": true, "isActive": true })).await?;
            report.default_pool_id = Some(id.to_string());
        }
    } else {
        proxy_pools::create(&serde_json::json!({
            "id": DEFAULT_FASTVPN_RELAY_POOL_ID,
            "name": DEFAULT_FASTVPN_RELAY_POOL_NAME,
            "proxyUrl": target_proxy_url,
            "type": "https",
            "noProxy": DEFAULT_NO_PROXY,
            "strictProxy": false,
            "vpnRotateUrl": target_rotate_url,
            "isActive": true,
            "isDefault": true,
        }))
        .await?;
        report.seeded_default_pool = true;
        report.default_pool_id = Some(DEFAULT_FASTVPN_RELAY_POOL_ID.to_string());
    }

    let settings_row = laravel::db::query!("SELECT data FROM settings WHERE id = 1")
        .select_one()
        .await?;
    if let Some(row) = settings_row {
        let raw: String = row.try_get("data")?;
        if let Ok(mut current) = serde_json::from_str::<Value>(&raw)
            && current
                .get("outboundProxyUrl")
                .and_then(Value::as_str)
                .is_some_and(is_legacy_namecheap_proxy_url)
            && let Some(map) = current.as_object_mut()
        {
            map.insert("outboundProxyUrl".into(), serde_json::json!(target_proxy_url));
            let no_proxy_empty = map
                .get("outboundNoProxy")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty());
            if no_proxy_empty {
                map.insert("outboundNoProxy".into(), serde_json::json!(DEFAULT_NO_PROXY));
            }
            settings::write(&current).await?;
            report.migrated_outbound_setting = true;
        }
    }

    Ok(report)
}

fn pool_to_resolution(pool: Value, source: &'static str) -> Option<ProxyResolution> {
    let url = pool_proxy_url(&pool)?;
    let pool_id = pool.get("id").and_then(Value::as_str).map(str::to_string);
    let pool_name = pool
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let strict_proxy = pool.get("strictProxy").and_then(Value::as_bool).unwrap_or(false);
    Some(ProxyResolution {
        url,
        pool_id,
        pool_name,
        pool: Some(pool),
        strict_proxy,
        source,
    })
}

pub fn is_combo_pool(pool: &Value) -> bool {
    pool.get("type").and_then(Value::as_str) == Some("combo")
}

pub fn combo_pool_ids(pool: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(arr) = pool.get("poolIds").and_then(Value::as_array) else {
        return out;
    };
    for item in arr {
        if let Some(id) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
            && !out.iter().any(|existing: &String| existing == id)
        {
            out.push(id.to_string());
        }
    }
    out
}

pub fn combo_strategy(pool: &Value) -> &str {
    match pool.get("comboStrategy").and_then(Value::as_str) {
        Some(s @ ("round-robin" | "random" | "lowest-latency" | "nearest")) => s,
        _ => "fallback",
    }
}

fn pool_is_usable(pool: &Value, target_url: Option<&str>, excluded_pool_ids: &[String]) -> bool {
    if is_combo_pool(pool) {
        return false;
    }
    if pool.get("isActive").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    if let Some(id) = pool.get("id").and_then(Value::as_str)
        && excluded_pool_ids.iter().any(|e| e == id)
    {
        return false;
    }
    if pool_proxy_url(pool).is_none() {
        return false;
    }
    if let (Some(target), Some(no_proxy)) = (target_url, pool.get("noProxy").and_then(Value::as_str))
        && should_bypass_no_proxy(target, no_proxy)
    {
        return false;
    }
    true
}

async fn resolve_combo_pool(
    provider_id: &str,
    combo: &Value,
    target_url: Option<&str>,
    excluded_pool_ids: &[String],
    source: &'static str,
) -> Option<ProxyResolution> {
    if combo.get("isActive").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let member_ids = combo_pool_ids(combo);
    if member_ids.is_empty() {
        return None;
    }
    let all_pools = proxy_pools::list().await.unwrap_or_default();
    let by_id: HashMap<&str, &Value> = all_pools
        .iter()
        .filter(|p| !is_combo_pool(p))
        .filter_map(|p| Some((p.get("id").and_then(Value::as_str)?, p)))
        .collect();
    let all_usable: Vec<Value> = member_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .filter(|p| pool_is_usable(p, target_url, excluded_pool_ids))
        .cloned()
        .collect();
    if all_usable.is_empty() {
        return None;
    }

    let now = Instant::now();
    let mut candidates: Vec<Value> = {
        let mut guard = blocked_pools().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = guard.get_mut(provider_id) {
            map.retain(|_, exp| *exp > now);
        }
        let blocked = guard.get(provider_id);
        all_usable
            .iter()
            .filter(|p| {
                let id = p.get("id").and_then(Value::as_str).unwrap_or("");
                !blocked.is_some_and(|m| m.contains_key(id))
            })
            .cloned()
            .collect()
    };

    if candidates.is_empty() {
        let guard = blocked_pools().lock().unwrap_or_else(|e| e.into_inner());
        let blocked = guard.get(provider_id);
        candidates = all_usable;
        candidates.sort_by_key(|p| {
            let id = p.get("id").and_then(Value::as_str).unwrap_or("");
            blocked
                .and_then(|m| m.get(id).copied())
                .unwrap_or_else(|| now + Duration::from_secs(3600))
        });
    }

    let strategy = combo_strategy(combo);
    let combo_id = combo.get("id").and_then(Value::as_str).unwrap_or("combo");
    let picked = match strategy {
        "round-robin" => {
            let cursor_key = format!("combo:{provider_id}:{combo_id}");
            let last_id = rr_cursors()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&cursor_key)
                .cloned();
            let idx = last_id
                .as_deref()
                .and_then(|lid| {
                    candidates
                        .iter()
                        .position(|p| p.get("id").and_then(Value::as_str) == Some(lid))
                })
                .map(|pos| (pos + 1) % candidates.len())
                .unwrap_or(0);
            let chosen = candidates[idx].clone();
            if let Some(id) = chosen.get("id").and_then(Value::as_str) {
                rr_cursors()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(cursor_key, id.to_string());
            }
            chosen
        }
        "lowest-latency" | "nearest" => {
            let mut ranked = candidates;
            rank_pools_by_latency(&mut ranked);
            ranked[0].clone()
        }
        "random" => {
            let idx = rand::random::<usize>() % candidates.len();
            candidates[idx].clone()
        }
        _ => candidates[0].clone(),
    };

    let mut res = pool_to_resolution(picked, source)?;
    let combo_name = combo.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if !combo_name.is_empty() {
        let member_name = res.pool_name.as_deref().unwrap_or("pool");
        res.pool_name = Some(format!("{combo_name} → {member_name}"));
    }
    Some(res)
}

async fn resolve_provider_strategy(
    provider_id: &str,
    strategy: &Value,
    target_url: Option<&str>,
    excluded_pool_ids: &[String],
) -> Option<ProxyResolution> {
    let rotate = strategy.get("rotateStrategy").and_then(Value::as_str).unwrap_or("none");

    if matches!(rotate, "lowest-latency" | "nearest" | "round-robin" | "random") {
        let all_usable: Vec<Value> = proxy_pools::list()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|p| pool_is_usable(p, target_url, excluded_pool_ids))
            .collect();

        if !all_usable.is_empty() {
            let now = Instant::now();
            let mut pools: Vec<Value> = {
                let mut guard = blocked_pools().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(map) = guard.get_mut(provider_id) {
                    map.retain(|_, exp| *exp > now);
                }
                let blocked = guard.get(provider_id);
                all_usable
                    .iter()
                    .filter(|p| {
                        let id = p.get("id").and_then(Value::as_str).unwrap_or("");
                        !blocked.is_some_and(|m| m.contains_key(id))
                    })
                    .cloned()
                    .collect()
            };

            if pools.is_empty() {
                // Every usable pool is cooling down; pick the one whose cooldown ends soonest.
                let guard = blocked_pools().lock().unwrap_or_else(|e| e.into_inner());
                let blocked = guard.get(provider_id);
                pools = all_usable;
                pools.sort_by_key(|p| {
                    let id = p.get("id").and_then(Value::as_str).unwrap_or("");
                    blocked
                        .and_then(|m| m.get(id).copied())
                        .unwrap_or_else(|| now + Duration::from_secs(3600))
                });
            } else {
                rank_pools_by_latency(&mut pools);
            }

            let picked = match rotate {
                "lowest-latency" | "nearest" => pools[0].clone(),
                "round-robin" => {
                    let last_id = rr_cursors()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(provider_id)
                        .cloned();
                    let idx = last_id
                        .as_deref()
                        .and_then(|lid| {
                            pools
                                .iter()
                                .position(|p| p.get("id").and_then(Value::as_str) == Some(lid))
                        })
                        .map(|pos| (pos + 1) % pools.len())
                        .unwrap_or(0);
                    let chosen = pools[idx].clone();
                    if let Some(id) = chosen.get("id").and_then(Value::as_str) {
                        rr_cursors()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(provider_id.to_string(), id.to_string());
                    }
                    chosen
                }
                _ => {
                    let idx = rand::random::<usize>() % pools.len();
                    pools[idx].clone()
                }
            };
            if let Some(res) = pool_to_resolution(picked, "provider_strategy") {
                return Some(res);
            }
        }
    } else if let Some(pool_id) = strategy
        .get("proxyPoolId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(Some(pool)) = proxy_pools::get(pool_id).await
    {
        if is_combo_pool(&pool) {
            return resolve_combo_pool(provider_id, &pool, target_url, excluded_pool_ids, "provider_combo").await;
        }
        if pool_is_usable(&pool, target_url, excluded_pool_ids)
            && let Some(res) = pool_to_resolution(pool, "provider_pool")
        {
            return Some(res);
        }
    }

    None
}

fn strategy_has_active_override(strategy: &Value) -> bool {
    let has_pool = strategy
        .get("proxyPoolId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_rotate = matches!(
        strategy.get("rotateStrategy").and_then(Value::as_str),
        Some("lowest-latency" | "nearest" | "round-robin" | "random")
    );
    has_pool || has_rotate
}

/// Resolve the outbound proxy for a provider request following the priority chain:
/// 0. For `noAuth` providers, explicit `settings.providerStrategies[provider_id]` override
///    (so stale `proxyPoolId` on auto-created connection rows never shadows the UI selector)
/// 1. Connection-bound proxy pool (`providerSpecificData.proxyPoolId` / `proxyPoolId`)
/// 2. Connection direct proxy (`connectionProxyUrl` / `proxyUrl`)
/// 3. Provider strategy (`settings.providerStrategies[provider_id]`)
/// 4. Global outbound proxy (`settings.outboundProxyEnabled` / `outboundProxyUrl`)
pub async fn resolve_proxy_for_request(
    provider_id: &str,
    connection: Option<&Value>,
    target_url: Option<&str>,
    excluded_pool_ids: &[String],
) -> Option<ProxyResolution> {
    let settings_val = settings::read().await.ok();
    let provider_strategy = settings_val
        .as_ref()
        .and_then(|s| s.get("providerStrategies"))
        .and_then(|m| m.get(provider_id));

    // 0. For noAuth providers (e.g. OpenCode), the dashboard configures proxy routing via
    // settings.providerStrategies rather than per-connection rows, so honor an explicit
    // strategy before any stale connection-level proxyPoolId.
    let is_no_auth = crate::services::gateway::providers::find(provider_id)
        .is_some_and(crate::services::gateway::providers::no_auth);
    if is_no_auth
        && let Some(strategy) = provider_strategy
        && strategy_has_active_override(strategy)
    {
        if let Some(pool_id) = strategy
            .get("proxyPoolId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !matches!(
                strategy.get("rotateStrategy").and_then(Value::as_str),
                Some("lowest-latency" | "nearest" | "round-robin" | "random")
            )
            && let Ok(Some(pool)) = proxy_pools::get(pool_id).await
            && is_combo_pool(&pool)
            && pool.get("isActive").and_then(Value::as_bool) != Some(false)
        {
            return resolve_combo_pool(provider_id, &pool, target_url, excluded_pool_ids, "provider_combo").await;
        }
        if let Some(res) = resolve_provider_strategy(provider_id, strategy, target_url, excluded_pool_ids).await {
            return Some(res);
        }
    }

    // 1. Connection-bound pool
    let conn_pool_id = connection
        .and_then(|c| {
            c.get("providerSpecificData")
                .and_then(|d| d.get("proxyPoolId"))
                .or_else(|| c.get("proxyPoolId"))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(pool_id) = conn_pool_id
        && let Ok(Some(pool)) = proxy_pools::get(pool_id).await
    {
        if is_combo_pool(&pool) && pool.get("isActive").and_then(Value::as_bool) != Some(false) {
            return resolve_combo_pool(provider_id, &pool, target_url, excluded_pool_ids, "connection_combo").await;
        }
        if pool_is_usable(&pool, target_url, excluded_pool_ids)
            && let Some(res) = pool_to_resolution(pool, "connection_pool")
        {
            return Some(res);
        }
    }

    // 2. Connection direct proxy
    if let Some(conn) = connection {
        let psd = conn.get("providerSpecificData");
        let legacy_enabled = psd
            .and_then(|d| d.get("connectionProxyEnabled"))
            .and_then(Value::as_bool)
            != Some(false);
        let direct_url = if legacy_enabled {
            psd.and_then(|d| d.get("connectionProxyUrl")).and_then(Value::as_str)
        } else {
            None
        }
        .or_else(|| conn.get("proxyUrl").and_then(Value::as_str))
        .or_else(|| psd.and_then(|d| d.get("proxyUrl")).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty());

        if let Some(url) = direct_url {
            let no_proxy = psd
                .and_then(|d| d.get("connectionNoProxy"))
                .or_else(|| conn.get("noProxy"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !target_url.is_some_and(|t| should_bypass_no_proxy(t, no_proxy)) {
                return Some(ProxyResolution {
                    url: url.to_string(),
                    pool_id: None,
                    pool_name: None,
                    pool: None,
                    strict_proxy: false,
                    source: "connection_direct",
                });
            }
        }
    }

    // 3. Provider strategy in settings
    if let Some(strategy) = provider_strategy {
        if let Some(pool_id) = strategy
            .get("proxyPoolId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !matches!(
                strategy.get("rotateStrategy").and_then(Value::as_str),
                Some("lowest-latency" | "nearest" | "round-robin" | "random")
            )
            && let Ok(Some(pool)) = proxy_pools::get(pool_id).await
            && is_combo_pool(&pool)
            && pool.get("isActive").and_then(Value::as_bool) != Some(false)
        {
            return resolve_combo_pool(provider_id, &pool, target_url, excluded_pool_ids, "provider_combo").await;
        }
        if let Some(res) = resolve_provider_strategy(provider_id, strategy, target_url, excluded_pool_ids).await {
            return Some(res);
        }
    }

    // 4. Global outbound proxy
    let outbound_enabled = settings_val
        .as_ref()
        .and_then(|s| s.get("outboundProxyEnabled"))
        .and_then(Value::as_bool);
    if outbound_enabled == Some(true)
        && let Some(url) = settings_val
            .as_ref()
            .and_then(|s| s.get("outboundProxyUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| !u.is_empty())
    {
        let no_proxy = settings_val
            .as_ref()
            .and_then(|s| s.get("outboundNoProxy"))
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_NO_PROXY);
        if !target_url.is_some_and(|t| should_bypass_no_proxy(t, no_proxy)) {
            if let Some(matched) =
                proxy_pools::list().await.unwrap_or_default().into_iter().find(|p| {
                    pool_is_usable(p, target_url, excluded_pool_ids) && pool_proxy_url(p).as_deref() == Some(url)
                })
                && let Some(res) = pool_to_resolution(matched, "global_outbound")
            {
                return Some(res);
            }
            return Some(ProxyResolution {
                url: url.to_string(),
                pool_id: None,
                pool_name: None,
                pool: None,
                strict_proxy: false,
                source: "global_outbound",
            });
        }
        return None;
    }

    if outbound_enabled == Some(false) {
        return None;
    }

    // 5. Default proxy pool fallback (e.g. fastvpnrelay)
    if let Some(default_url) = configured_default_proxy_url() {
        let all_pools = proxy_pools::list().await.unwrap_or_default();
        let chosen = all_pools
            .iter()
            .find(|p| {
                p.get("isDefault").and_then(Value::as_bool) == Some(true)
                    && pool_is_usable(p, target_url, excluded_pool_ids)
            })
            .or_else(|| {
                all_pools.iter().find(|p| {
                    p.get("id").and_then(Value::as_str) == Some(DEFAULT_FASTVPN_RELAY_POOL_ID)
                        && pool_is_usable(p, target_url, excluded_pool_ids)
                })
            })
            .cloned();
        if let Some(pool) = chosen
            && let Some(res) = pool_to_resolution(pool, "default_pool")
        {
            return Some(res);
        }
        if std::env::var("DEFAULT_PROXY_URL").is_ok_and(|v| !v.trim().is_empty())
            && !target_url.is_some_and(|t| should_bypass_no_proxy(t, DEFAULT_NO_PROXY))
        {
            return Some(ProxyResolution {
                url: default_url,
                pool_id: None,
                pool_name: Some(DEFAULT_FASTVPN_RELAY_POOL_NAME.to_string()),
                pool: None,
                strict_proxy: false,
                source: "default_pool",
            });
        }
    }

    None
}

/// Returns true if excluding `candidate_exclude_id` still leaves another usable proxy pool
/// for this provider/request (so failover never silently drops to direct host IP).
pub async fn has_alternative_proxy_pool(
    provider_id: &str,
    connection: Option<&Value>,
    target_url: Option<&str>,
    excluded_pool_ids: &[String],
    candidate_exclude_id: &str,
) -> bool {
    let mut next_excluded = excluded_pool_ids.to_vec();
    if !next_excluded.iter().any(|id| id == candidate_exclude_id) {
        next_excluded.push(candidate_exclude_id.to_string());
    }
    resolve_proxy_for_request(provider_id, connection, target_url, &next_excluded)
        .await
        .is_some()
}

/// HTTP client wrapper that transparently rewrites requests through a serverless HTTP relay
/// (`x-relay-target`, `x-relay-path`, `x-relay-secret`) when configured with one.
#[derive(Clone)]
pub struct RelayClient {
    inner: reqwest::Client,
    proxy: Option<ProxyResolution>,
}

impl Default for RelayClient {
    fn default() -> Self {
        Self {
            inner: build_http_client(None, None).unwrap_or_default(),
            proxy: None,
        }
    }
}

impl RelayClient {
    pub fn new(proxy: Option<&ProxyResolution>, timeout: Option<Duration>) -> Result<Self, String> {
        let inner = build_http_client_for_resolution(proxy, timeout)?;
        Ok(Self {
            inner,
            proxy: proxy.cloned(),
        })
    }

    pub fn from_client(inner: reqwest::Client, proxy: Option<ProxyResolution>) -> Self {
        Self { inner, proxy }
    }

    pub fn request<U: AsRef<str>>(&self, method: reqwest::Method, url: U) -> reqwest::RequestBuilder {
        let raw_url = url.as_ref();
        if let Some(ref p) = self.proxy
            && p.is_serverless_relay()
            && let Some((origin, path)) = split_relay_target(raw_url)
        {
            let mut req = self
                .inner
                .request(method, &p.url)
                .header("x-relay-target", origin)
                .header("x-relay-path", path);
            if let Some(secret) = p.relay_secret() {
                req = req.header("x-relay-secret", secret);
            }
            return req;
        }
        self.inner.request(method, raw_url)
    }

    pub fn get<U: AsRef<str>>(&self, url: U) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::GET, url)
    }

    pub fn post<U: AsRef<str>>(&self, url: U) -> reqwest::RequestBuilder {
        self.request(reqwest::Method::POST, url)
    }
}

/// Build a `reqwest::Client` optionally configured with a proxy URL and timeout.
/// When `proxy` is `None` or empty, `.no_proxy()` is explicitly set so `reqwest`'s
/// `system-proxy` feature never hijacks direct host-IP checks or serverless relay calls.
pub fn build_http_client(proxy: Option<&str>, timeout: Option<Duration>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .tcp_keepalive(Duration::from_secs(30));
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if let Some(raw) = proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let p = reqwest::Proxy::all(raw).map_err(|e| format!("Invalid proxy url: {e}"))?;
        builder = builder.proxy(p);
    } else {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| format!("Proxy client error: {e}"))
}

/// Build a `reqwest::Client` for a `ProxyResolution`, bypassing HTTP CONNECT proxying
/// for serverless HTTP relays (which are called directly with `x-relay-*` headers).
pub fn build_http_client_for_resolution(
    proxy: Option<&ProxyResolution>,
    timeout: Option<Duration>,
) -> Result<reqwest::Client, String> {
    match proxy {
        Some(res) if !res.is_serverless_relay() => build_http_client(Some(&res.url), timeout),
        _ => build_http_client(None, timeout),
    }
}

impl ProxyResolution {
    /// Returns true when this proxy came from a combo or rotation strategy that supports
    /// automatic failover to another member pool.
    pub fn is_failover_source(&self) -> bool {
        matches!(self.source, "provider_combo" | "connection_combo" | "provider_strategy")
    }

    /// Returns true when this resolved proxy is a serverless HTTP relay endpoint.
    pub fn is_serverless_relay(&self) -> bool {
        if let Some(ref pool) = self.pool {
            return is_serverless_relay(pool, &self.url);
        }
        is_serverless_relay_url(&self.url)
    }

    /// Returns the trimmed `relaySecret` configured on this pool, if any.
    pub fn relay_secret(&self) -> Option<&str> {
        self.pool
            .as_ref()
            .and_then(|p| p.get("relaySecret"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Rewrite `target_url` and inject `x-relay-target` / `x-relay-path` / `x-relay-secret`
    /// headers when routing through a serverless HTTP relay. Leaves non-relay proxies untouched.
    pub fn rewrite_request_for_relay(
        &self,
        target_url: &str,
        headers: &mut reqwest::header::HeaderMap,
    ) -> Result<String, String> {
        if !self.is_serverless_relay() {
            return Ok(target_url.to_string());
        }
        let (origin, path) =
            split_relay_target(target_url).ok_or_else(|| format!("Invalid target URL: {target_url}"))?;
        let origin_val =
            reqwest::header::HeaderValue::from_str(&origin).map_err(|e| format!("Invalid x-relay-target: {e}"))?;
        let path_val =
            reqwest::header::HeaderValue::from_str(&path).map_err(|e| format!("Invalid x-relay-path: {e}"))?;
        headers.insert(reqwest::header::HeaderName::from_static("x-relay-target"), origin_val);
        headers.insert(reqwest::header::HeaderName::from_static("x-relay-path"), path_val);
        if let Some(secret) = self.relay_secret() {
            let secret_val =
                reqwest::header::HeaderValue::from_str(secret).map_err(|e| format!("Invalid x-relay-secret: {e}"))?;
            headers.insert(reqwest::header::HeaderName::from_static("x-relay-secret"), secret_val);
        }
        Ok(self.url.clone())
    }
}

/// Return `true` only if `ip` is a globally routable public address.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                // Carrier-grade NAT (100.64.0.0/10)
                || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
                // Benchmarking (198.18.0.0/15)
                || (octets[0] == 198 && (octets[1] & 0xfe) == 18))
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Unique local (fc00::/7)
                || (seg0 & 0xfe00) == 0xfc00
                // Link-local (fe80::/10)
                || (seg0 & 0xffc0) == 0xfe80)
        }
    }
}

/// Validate that `raw` is an `http`/`https` URL and return the parsed URL alongside
/// its validated public socket addresses so callers can pin DNS against rebinding.
pub async fn resolve_and_validate_public_url(raw: &str) -> Result<(url::Url, Vec<std::net::SocketAddr>), String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|e| format!("Invalid URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Only http:// and https:// URLs are allowed".to_string());
    }
    let host = parsed
        .host_str()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "URL must include a valid host".to_string())?;
    let host_unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&host);
    if host_unbracketed == "localhost"
        || host_unbracketed.ends_with(".localhost")
        || host_unbracketed.ends_with(".local")
        || host_unbracketed == "metadata.google.internal"
    {
        return Err("Requests to local or internal hosts are blocked".to_string());
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    if let Ok(ip) = IpAddr::from_str(host_unbracketed) {
        if !is_public_ip(ip) {
            return Err("Requests to private, loopback, or reserved IP addresses are blocked".to_string());
        }
        return Ok((parsed, vec![std::net::SocketAddr::new(ip, port)]));
    }
    let addrs = tokio::net::lookup_host((host_unbracketed, port))
        .await
        .map_err(|e| format!("Failed to resolve host: {e}"))?;
    let mut validated = Vec::new();
    for addr in addrs {
        if !is_public_ip(addr.ip()) {
            return Err("URL resolves to a private, loopback, or reserved IP address".to_string());
        }
        validated.push(addr);
    }
    if validated.is_empty() {
        return Err("Host did not resolve to any IP address".to_string());
    }
    Ok((parsed, validated))
}

/// Validate that `raw` is an `http`/`https` URL resolving strictly to public IP addresses.
pub async fn validate_public_url(raw: &str) -> Result<url::Url, String> {
    resolve_and_validate_public_url(raw).await.map(|(url, _)| url)
}

/// Validate a provider endpoint URL: allows local loopback servers (Ollama, vLLM, LM Studio)
/// in all environments while blocking link-local/metadata and private LAN addresses.
pub async fn validate_provider_endpoint_url(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|err| format!("Invalid URL: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("URL must use http:// or https://".to_string());
    }
    if let Some(host) = parsed.host_str() {
        let bare = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        let is_loopback = bare == "localhost" || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if is_loopback && parsed.port() != Some(0) {
            return Ok(parsed);
        }
    }
    validate_public_url(raw).await
}

/// Validate an IPv4 or IPv6 literal (with optional surrounding `[...]`).
pub fn is_ip_address(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    IpAddr::from_str(unbracketed).is_ok()
}

/// Extract the first valid IP address from an httpbin (`{"origin":"..."}`) or
/// ipify (`{"ip":"..."}`) JSON response body.
pub fn egress_ip_from(body: &str) -> Option<String> {
    if body.trim().is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(body).ok()?;
    let raw = parsed
        .get("origin")
        .or_else(|| parsed.get("ip"))
        .and_then(Value::as_str)?;
    let first = raw.split(',').next()?.trim();
    if !is_ip_address(first) {
        return None;
    }
    let unbracketed = first
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(first);
    Some(unbracketed.to_string())
}

async fn lookup_egress_ip(client: &reqwest::Client, urls: &[String]) -> (Option<String>, Option<String>) {
    let mut attempts = Vec::new();
    for url in urls {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| url.clone());
        match client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, "9Router")
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                let text = resp.text().await.unwrap_or_default();
                if let Some(ip) = egress_ip_from(&text) {
                    return (Some(ip), None);
                }
                attempts.push(format!("{host} answered without an address"));
            }
            Ok(resp) => attempts.push(format!("{host} answered {}", resp.status().as_u16())),
            Err(err) => attempts.push(format!("{host}: {err}")),
        }
    }
    (None, Some(attempts.join("; ")))
}

/// Probe reachability of `target_url` through `proxy_url`, then compare the
/// proxied egress IP against the host's direct egress IP.
pub async fn probe_proxy(
    proxy_url: &str,
    target_url: &str,
    host_ip_hint: Option<&str>,
    egress_urls: Option<&[String]>,
) -> ProxyProbeOutcome {
    let test_timeout = env_u64("PROXY_TEST_TIMEOUT_SECS", DEFAULT_TEST_TIMEOUT_SECS);
    let client = match build_http_client(Some(proxy_url), Some(Duration::from_secs(test_timeout))) {
        Ok(c) => c,
        Err(error) => {
            return ProxyProbeOutcome {
                ok: false,
                status: None,
                status_text: None,
                elapsed_ms: 0,
                error: Some(error),
                egress_ip: None,
                egress_ip_error: None,
                host_ip: None,
                egress_changed: None,
            };
        }
    };

    let started = Instant::now();
    let resp = match client.get(target_url).send().await {
        Ok(r) => r,
        Err(err) => {
            let msg = if err.is_timeout() {
                "Proxy test timed out".to_string()
            } else {
                err.to_string()
            };
            return ProxyProbeOutcome {
                ok: false,
                status: None,
                status_text: None,
                elapsed_ms: started.elapsed().as_millis() as i64,
                error: Some(msg),
                egress_ip: None,
                egress_ip_error: None,
                host_ip: None,
                egress_changed: None,
            };
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as i64;
    let status = resp.status();
    let status_code = status.as_u16();
    let status_text = status.canonical_reason().map(str::to_string);
    let ok = status.is_success() || status.is_client_error();

    let (egress_ip, egress_ip_error, host_ip, egress_changed) = if ok {
        let default_urls = default_egress_urls();
        let urls = egress_urls.unwrap_or(&default_urls);
        let egress_timeout = env_u64("EGRESS_TIMEOUT_SECS", EGRESS_TIMEOUT_SECS);

        let egress_client =
            build_http_client(Some(proxy_url), Some(Duration::from_secs(egress_timeout))).unwrap_or(client);
        let (eip, eerr) = lookup_egress_ip(&egress_client, urls).await;

        let hip = if let Some(hint) = host_ip_hint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(hint.to_string())
        } else if let Ok(direct_client) = build_http_client(None, Some(Duration::from_secs(egress_timeout))) {
            lookup_egress_ip(&direct_client, urls).await.0
        } else {
            None
        };

        let changed = match (&eip, &hip) {
            (Some(e), Some(h)) => Some(e != h),
            _ => None,
        };
        (eip, eerr, hip, changed)
    } else {
        (None, None, None, None)
    };

    ProxyProbeOutcome {
        ok,
        status: Some(status_code),
        status_text,
        elapsed_ms,
        error: if ok {
            None
        } else {
            Some(format!("Proxy test failed with status {status_code}"))
        },
        egress_ip,
        egress_ip_error,
        host_ip,
        egress_changed,
    }
}

/// Returns true when a proxy pool is a serverless HTTP relay (`netlify`, `vercel`, `cloudflare`).
pub fn is_serverless_relay_type(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "netlify" | "vercel" | "cloudflare" | "cf" | "worker"
    )
}

/// Infer the serverless relay provider (`"vercel"`, `"cloudflare"`, `"netlify"`) from a URL.
pub fn infer_serverless_relay_type(url: &str) -> Option<&'static str> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();
    if host.ends_with(".vercel.app") {
        Some("vercel")
    } else if host.ends_with(".workers.dev") {
        Some("cloudflare")
    } else if host.ends_with(".netlify.app") || path.contains("/.netlify/functions/relay") {
        Some("netlify")
    } else {
        None
    }
}

/// Returns true when a URL points at a known serverless relay endpoint.
pub fn is_serverless_relay_url(url: &str) -> bool {
    infer_serverless_relay_type(url).is_some()
}

/// Returns true when a proxy pool should be probed/called as a serverless HTTP relay
/// rather than an HTTP CONNECT / SOCKS5 proxy.
pub fn is_serverless_relay(pool: &Value, proxy_url: &str) -> bool {
    if let Some(kind) = pool.get("type").and_then(Value::as_str)
        && is_serverless_relay_type(kind)
    {
        return true;
    }
    is_serverless_relay_url(proxy_url)
}

fn split_relay_target(target_url: &str) -> Option<(String, String)> {
    let parsed = reqwest::Url::parse(target_url).ok()?;
    let host = parsed.host_str()?;
    let origin = match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    };
    let mut path = parsed.path().to_string();
    if path.is_empty() {
        path = "/".to_string();
    }
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }
    Some((origin, path))
}

async fn relay_get(
    client: &reqwest::Client,
    relay_url: &str,
    target_url: &str,
    relay_secret: Option<&str>,
) -> Result<reqwest::Response, String> {
    let (origin, path) = split_relay_target(target_url).ok_or_else(|| format!("Invalid target URL: {target_url}"))?;
    let mut req = client
        .get(relay_url)
        .header(reqwest::header::USER_AGENT, "9Router")
        .header("x-relay-target", origin)
        .header("x-relay-path", path);
    if let Some(secret) = relay_secret.filter(|s| !s.is_empty()) {
        req = req.header("x-relay-secret", secret);
    }
    req.send().await.map_err(|err| {
        if err.is_timeout() {
            "Relay test timed out".to_string()
        } else {
            err.to_string()
        }
    })
}

async fn lookup_relay_egress_ip(
    client: &reqwest::Client,
    relay_url: &str,
    relay_secret: Option<&str>,
    urls: &[String],
) -> (Option<String>, Option<String>) {
    let mut attempts = Vec::new();
    for url in urls {
        match relay_get(client, relay_url, url, relay_secret).await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(text) = resp.text().await
                    && let Some(ip) = egress_ip_from(&text)
                {
                    return (Some(ip), None);
                }
                attempts.push(format!("{url}: invalid ip response"));
            }
            Ok(resp) => attempts.push(format!("{url}: HTTP {}", resp.status().as_u16())),
            Err(err) => attempts.push(format!("{url}: {err}")),
        }
    }
    (None, Some(attempts.join("; ")))
}

/// Probe a proxy pool, automatically using direct `x-relay-target` / `x-relay-path` /
/// `x-relay-secret` requests for serverless HTTP relays (Netlify, Vercel, Cloudflare)
/// and normal proxy tunneling for HTTP/HTTPS/SOCKS5 proxies.
pub async fn probe_relay_pool(
    pool: &Value,
    proxy_url: &str,
    target_url: &str,
    host_ip_hint: Option<&str>,
    egress_urls: Option<&[String]>,
) -> ProxyProbeOutcome {
    if !is_serverless_relay(pool, proxy_url) {
        return probe_proxy(proxy_url, target_url, host_ip_hint, egress_urls).await;
    }

    let test_timeout = env_u64("PROXY_TEST_TIMEOUT_SECS", DEFAULT_TEST_TIMEOUT_SECS);
    let client = match build_http_client(None, Some(Duration::from_secs(test_timeout))) {
        Ok(c) => c,
        Err(error) => {
            return ProxyProbeOutcome {
                ok: false,
                status: None,
                status_text: None,
                elapsed_ms: 0,
                error: Some(error),
                egress_ip: None,
                egress_ip_error: None,
                host_ip: None,
                egress_changed: None,
            };
        }
    };

    let relay_secret = pool.get("relaySecret").and_then(Value::as_str);
    let started = Instant::now();
    let resp = match relay_get(&client, proxy_url, target_url, relay_secret).await {
        Ok(r) => r,
        Err(error) => {
            return ProxyProbeOutcome {
                ok: false,
                status: None,
                status_text: None,
                elapsed_ms: started.elapsed().as_millis() as i64,
                error: Some(error),
                egress_ip: None,
                egress_ip_error: None,
                host_ip: None,
                egress_changed: None,
            };
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as i64;
    let status = resp.status();
    let status_code = status.as_u16();
    let status_text = status.canonical_reason().map(str::to_string);
    let vercel_error = resp
        .headers()
        .get("x-vercel-error")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let vercel_mitigated = resp.headers().get("x-vercel-mitigated").is_some();

    let body_preview = if vercel_error.is_some() || matches!(status_code, 401 | 403 | 404 | 405 | 500..=599) {
        resp.text().await.unwrap_or_default()
    } else {
        String::new()
    };
    let lower_body = body_preview.to_ascii_lowercase();
    let relay_auth_err = matches!(status_code, 401 | 403) && lower_body.contains("unauthorized relay");
    let vercel_sso_err = matches!(status_code, 401 | 403)
        && !relay_auth_err
        && (vercel_mitigated
            || lower_body.contains("vercel")
            || lower_body.contains("authentication")
            || lower_body.contains("sso"));
    let relay_route_err = matches!(status_code, 404 | 405);
    let ok_reach = vercel_error.is_none()
        && !relay_auth_err
        && !vercel_sso_err
        && !relay_route_err
        && (status.is_success() || status.is_client_error());

    let (egress_ip, egress_ip_error, host_ip, egress_changed) = if ok_reach {
        let default_urls = default_egress_urls();
        let urls = egress_urls.unwrap_or(&default_urls);
        let egress_timeout = env_u64("EGRESS_TIMEOUT_SECS", EGRESS_TIMEOUT_SECS);
        let egress_client = build_http_client(None, Some(Duration::from_secs(egress_timeout))).unwrap_or(client);
        let (eip, eerr) = lookup_relay_egress_ip(&egress_client, proxy_url, relay_secret, urls).await;

        let hip = if let Some(hint) = host_ip_hint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(hint.to_string())
        } else {
            lookup_egress_ip(&egress_client, urls).await.0
        };

        let changed = match (&eip, &hip) {
            (Some(e), Some(h)) => Some(e != h),
            _ => None,
        };
        (eip, eerr, hip, changed)
    } else {
        (None, None, None, None)
    };

    let (ok, error) = if !ok_reach {
        let msg = if let Some(code) = vercel_error {
            format!("Vercel relay error ({code})")
        } else if relay_auth_err {
            "Relay rejected x-relay-secret (401 Unauthorized)".to_string()
        } else if vercel_sso_err {
            "Vercel Deployment Protection is blocking relay requests — redeploy relay to disable SSO protection"
                .to_string()
        } else if relay_route_err {
            format!("Relay endpoint returned HTTP {status_code} — redeploy relay")
        } else if !body_preview.is_empty() {
            format!("Relay test failed ({status_code}): {body_preview}")
        } else {
            format!("Relay test failed with status {status_code}")
        };
        (false, Some(msg))
    } else if egress_ip.is_none() {
        (
            false,
            Some(
                egress_ip_error
                    .clone()
                    .unwrap_or_else(|| "Relay did not return a valid egress IP — check relay deployment".to_string()),
            ),
        )
    } else if egress_changed == Some(false) {
        (
            false,
            Some(format!(
                "Relay egress IP ({}) matches host IP — relay is not masking egress or is leaking X-Forwarded-For; redeploy relay",
                egress_ip.as_deref().unwrap_or("unknown")
            )),
        )
    } else {
        (true, None)
    };

    ProxyProbeOutcome {
        ok,
        status: Some(status_code),
        status_text,
        elapsed_ms,
        error,
        egress_ip,
        egress_ip_error,
        host_ip,
        egress_changed,
    }
}
