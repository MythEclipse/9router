//! Unified proxy resolution, credential-safe URL redaction, and egress-IP probing
//! for gateway requests, OAuth refreshes, quota fetches, and proxy-pool tests.

use std::collections::HashMap;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::services::storage::{proxy_pools, settings};

pub const EGRESS_PROBE_URL: &str = "https://httpbin.org/ip";
pub const EGRESS_PROBE_FALLBACK_URL: &str = "https://api.ipify.org?format=json";
const DEFAULT_TEST_TIMEOUT_SECS: u64 = 8;
const EGRESS_TIMEOUT_SECS: u64 = 6;

static RR_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn smart_pool_map() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn invalidate_smart_pool(provider_id: &str, pool_id: &str) {
    let mut guard = smart_pool_map().lock().unwrap_or_else(|e| e.into_inner());
    if guard.get(provider_id).map(String::as_str) == Some(pool_id) {
        guard.remove(provider_id);
    }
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
        let pattern = entry.split(':').next().unwrap_or(&entry);
        let bare = pattern.trim_start_matches('.');
        if host == bare || host.ends_with(&format!(".{bare}")) {
            return true;
        }
    }
    false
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

fn pool_is_usable(pool: &Value, target_url: Option<&str>, excluded_pool_ids: &[String]) -> bool {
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

/// Resolve the outbound proxy for a provider request following the priority chain:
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
        && pool_is_usable(&pool, target_url, excluded_pool_ids)
        && let Some(res) = pool_to_resolution(pool, "connection_pool")
    {
        return Some(res);
    }

    // 2. Connection direct proxy
    if let Some(conn) = connection {
        let psd = conn.get("providerSpecificData");
        let legacy_enabled = psd
            .and_then(|d| d.get("connectionProxyEnabled"))
            .and_then(Value::as_bool)
            != Some(false);
        let direct_url = if legacy_enabled {
            psd.and_then(|d| d.get("connectionProxyUrl"))
                .and_then(Value::as_str)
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
    let settings_val = settings::read().await.ok();
    if let Some(strategy) = settings_val
        .as_ref()
        .and_then(|s| s.get("providerStrategies"))
        .and_then(|m| m.get(provider_id))
    {
        let rotate = strategy
            .get("rotateStrategy")
            .and_then(Value::as_str)
            .unwrap_or("none");

        if matches!(rotate, "smart" | "round-robin" | "random") {
            let pools: Vec<Value> = proxy_pools::list()
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|p| pool_is_usable(p, target_url, excluded_pool_ids))
                .collect();
            if !pools.is_empty() {
                let picked = match rotate {
                    "smart" => {
                        let sticky_id = {
                            let guard = smart_pool_map().lock().unwrap_or_else(|e| e.into_inner());
                            guard.get(provider_id).cloned()
                        };
                        let chosen = sticky_id
                            .as_deref()
                            .and_then(|sid| pools.iter().find(|p| p.get("id").and_then(Value::as_str) == Some(sid)))
                            .cloned()
                            .unwrap_or_else(|| pools[0].clone());
                        if let Some(id) = chosen.get("id").and_then(Value::as_str) {
                            let mut guard = smart_pool_map().lock().unwrap_or_else(|e| e.into_inner());
                            guard.insert(provider_id.to_string(), id.to_string());
                        }
                        chosen
                    }
                    "round-robin" => {
                        let idx = RR_COUNTER.fetch_add(1, Ordering::Relaxed) % pools.len();
                        pools[idx].clone()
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
            && pool_is_usable(&pool, target_url, excluded_pool_ids)
            && let Some(res) = pool_to_resolution(pool, "provider_pool")
        {
            return Some(res);
        }
    }

    // 4. Global outbound proxy
    if let Some(s) = settings_val.as_ref()
        && s.get("outboundProxyEnabled").and_then(Value::as_bool) == Some(true)
        && let Some(url) = s
            .get("outboundProxyUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| !u.is_empty())
    {
        let no_proxy = s.get("outboundNoProxy").and_then(Value::as_str).unwrap_or("");
        if !target_url.is_some_and(|t| should_bypass_no_proxy(t, no_proxy)) {
            return Some(ProxyResolution {
                url: url.to_string(),
                pool_id: None,
                pool_name: None,
                pool: None,
                strict_proxy: false,
                source: "global_outbound",
            });
        }
    }

    None
}

/// Build a `reqwest::Client` optionally configured with a proxy URL and timeout.
pub fn build_http_client(proxy: Option<&str>, timeout: Option<Duration>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder();
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if let Some(raw) = proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let p = reqwest::Proxy::all(raw).map_err(|e| format!("Invalid proxy url: {e}"))?;
        builder = builder.proxy(p);
    }
    builder.build().map_err(|e| format!("Proxy client error: {e}"))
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
    let client = match build_http_client(Some(proxy_url), Some(Duration::from_secs(DEFAULT_TEST_TIMEOUT_SECS))) {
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
        let default_urls = [EGRESS_PROBE_URL.to_string(), EGRESS_PROBE_FALLBACK_URL.to_string()];
        let urls = egress_urls.unwrap_or(&default_urls);

        let egress_client =
            build_http_client(Some(proxy_url), Some(Duration::from_secs(EGRESS_TIMEOUT_SECS))).unwrap_or(client);
        let (eip, eerr) = lookup_egress_ip(&egress_client, urls).await;

        let hip = if let Some(hint) = host_ip_hint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(hint.to_string())
        } else if let Ok(direct_client) = build_http_client(None, Some(Duration::from_secs(EGRESS_TIMEOUT_SECS))) {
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
