//! VPN exit rotation for proxy pools that declare `vpnRotateUrl`
//! (e.g. `fastvpnrelay` at `https://relay.asepharyana.my.id/api/rotate`).
//!
//! Three guards match the upstream `vpnRotation.ts` contract:
//! - In-flight deduplication: concurrent rate-limit errors share one dial.
//! - Cooldown (`VPN_ROTATE_COOLDOWN_MS` = 20s): callers inside the cooldown window
//!   receive `ok: true, from_cooldown: true` so they retry on the freshly dialled exit.
//! - Fail-open: an unreachable or failing rotator returns `ok: false` so the caller
//!   falls back to excluding the pool instead of hanging.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::watch;

pub const VPN_ROTATE_COOLDOWN_MS: u64 = 20_000;
const ROTATE_TIMEOUT_SECS: u64 = 45;
const DEFAULT_PREFERRED_REGIONS: &[&str] = &["SG", "MY", "ID", "HK", "JP", "TW", "TH", "VN", "KR", "AU"];

#[derive(Clone, Debug)]
pub struct VpnRotateResult {
    pub ok: bool,
    pub from_cooldown: bool,
    pub old_ip: Option<String>,
    pub new_ip: Option<String>,
    pub profile: Option<String>,
    pub latency_ms: Option<i64>,
    pub error: Option<String>,
}

impl VpnRotateResult {
    fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            from_cooldown: false,
            old_ip: None,
            new_ip: None,
            profile: None,
            latency_ms: None,
            error: Some(error.into()),
        }
    }
}

struct PoolRotationState {
    last_rotated_at: Option<Instant>,
    inflight: Option<watch::Receiver<Option<VpnRotateResult>>>,
}

fn state_store() -> &'static Mutex<HashMap<String, PoolRotationState>> {
    static STORE: OnceLock<Mutex<HashMap<String, PoolRotationState>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Does this proxy pool declare a `vpnRotateUrl` sidecar endpoint?
pub fn is_rotatable_pool(pool: &Value) -> bool {
    pool.get("vpnRotateUrl")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

/// Should a proxy/VPN exit be rotated after this upstream status or error text?
///
/// Mirrors `shouldRotateProxy`: 400/404/422 are request-scoped mistakes and must
/// not burn a clean IP.
pub fn should_rotate_proxy(status: u16, error_text: &str) -> bool {
    if status == 0 || status >= 500 || matches!(status, 401 | 402 | 403 | 429) {
        return true;
    }
    let lower = error_text.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    [
        "rate limit",
        "rate_limit",
        "too many requests",
        "freeusagelimiterror",
        "quota exceeded",
        "overloaded",
        "capacity",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Errors scoped to an account, license, or API quota rather than the egress IP.
/// Rotating a shared VPN exit for these wastes profiles and drops active tunnels.
pub fn is_account_scoped_error(provider_id: &str, status: u16, error_text: &str) -> bool {
    let lower = error_text.to_ascii_lowercase();
    if super::account_rotation::is_codebuddy_provider(provider_id) {
        if super::account_rotation::parse_codebuddy_error(error_text).is_some_and(|e| e.is_frequency_limit) {
            return true;
        }
        if status == 403
            && (lower.contains("\"code\":11140")
                || lower.contains("request illegal")
                || lower.contains("account has been restricted"))
        {
            return true;
        }
    }
    if status == 402 && lower.contains("monthly_request_count") {
        return true;
    }
    if status == 403 && lower.contains("temporarily suspended") {
        return true;
    }
    if status == 429 && lower.contains("user_request_rate_limit") {
        return true;
    }
    false
}

fn preferred_regions(pool: &Value) -> Vec<String> {
    if let Some(arr) = pool.get("vpnPreferredRegions").and_then(Value::as_array) {
        let list: Vec<String> = arr
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            return list;
        }
    }
    if let Some(s) = pool.get("vpnPreferredRegions").and_then(Value::as_str) {
        let list: Vec<String> = s
            .split(',')
            .map(|p| p.trim().to_ascii_uppercase())
            .filter(|p| !p.is_empty())
            .collect();
        if !list.is_empty() {
            return list;
        }
    }
    DEFAULT_PREFERRED_REGIONS.iter().map(|s| (*s).to_string()).collect()
}

pub async fn rotate_vpn_exit(pool: &Value, reason: &str) -> VpnRotateResult {
    let cooldown_ms = std::env::var("VPN_ROTATE_COOLDOWN_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(VPN_ROTATE_COOLDOWN_MS);
    rotate_vpn_exit_with_cooldown(pool, reason, Duration::from_millis(cooldown_ms)).await
}

fn validate_rotate_url(raw: &str) -> Result<(), String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|_| "Invalid vpnRotateUrl".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("vpnRotateUrl must use http:// or https://".to_string());
    }
    let host = parsed
        .host_str()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "vpnRotateUrl must include a valid host".to_string())?;
    if host == "metadata.google.internal" || host.starts_with("169.254.") || host.starts_with("[fe80:") {
        return Err("vpnRotateUrl cannot target link-local or metadata hosts".to_string());
    }
    let allowed_env = std::env::var("VPN_ROTATE_ALLOWED_HOSTS")
        .unwrap_or_else(|_| "127.0.0.1,localhost,relay.asepharyana.my.id".to_string());
    let mut allowed = allowed_env
        .split(',')
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| !entry.is_empty())
        .any(|entry| entry == host);
    if !allowed
        && let Ok(default_rotate) = std::env::var("DEFAULT_VPN_ROTATE_URL")
        && let Ok(default_parsed) = url::Url::parse(default_rotate.trim())
        && let Some(default_host) = default_parsed.host_str()
    {
        allowed = default_host.trim().to_ascii_lowercase() == host;
    }
    if !allowed {
        return Err("vpnRotateUrl host is not in VPN_ROTATE_ALLOWED_HOSTS".to_string());
    }
    Ok(())
}

fn extract_rotate_token(pool: &Value) -> Option<String> {
    for key in ["vpnRotateToken", "relayToken"] {
        if let Some(tok) = pool
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(tok.to_string());
        }
    }
    if let Some(raw_proxy) = pool
        .get("proxyUrl")
        .or_else(|| pool.get("url"))
        .or_else(|| pool.get("proxy"))
        .and_then(Value::as_str)
        && let Ok(parsed) = url::Url::parse(raw_proxy.trim())
        && let Some(password) = parsed.password().map(str::trim).filter(|s| !s.is_empty())
    {
        return Some(password.to_string());
    }
    None
}

struct InflightGuard {
    key: String,
    tx: Option<watch::Sender<Option<VpnRotateResult>>>,
    finished: bool,
}

impl InflightGuard {
    fn finish(mut self, result: &VpnRotateResult) {
        self.finished = true;
        {
            let mut guard = state_store().lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.entry(self.key.clone()).or_insert(PoolRotationState {
                last_rotated_at: None,
                inflight: None,
            });
            if result.ok {
                entry.last_rotated_at = Some(Instant::now());
            }
            entry.inflight = None;
        }
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(result.clone()));
        }
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut guard = state_store().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(&self.key) {
            entry.inflight = None;
        }
        drop(guard);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(VpnRotateResult::failed(
                "VPN rotation interrupted (leader cancelled)",
            )));
        }
    }
}

pub async fn rotate_vpn_exit_with_cooldown(pool: &Value, reason: &str, cooldown: Duration) -> VpnRotateResult {
    let Some(rotate_url) = pool
        .get("vpnRotateUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return VpnRotateResult::failed("Missing vpnRotateUrl");
    };
    if let Err(err) = validate_rotate_url(&rotate_url) {
        return VpnRotateResult::failed(err);
    }

    let key = pool
        .get("id")
        .or_else(|| pool.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("pool")
        .to_string();
    let regions = preferred_regions(pool);
    let bearer_token = extract_rotate_token(pool);
    enum Action {
        Wait(watch::Receiver<Option<VpnRotateResult>>),
        Cooldown,
        Dial(watch::Sender<Option<VpnRotateResult>>),
    }

    let action = {
        let mut guard = state_store().lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(key.clone()).or_insert(PoolRotationState {
            last_rotated_at: None,
            inflight: None,
        });
        if let Some(rx) = entry.inflight.clone() {
            Action::Wait(rx)
        } else if entry.last_rotated_at.is_some_and(|at| at.elapsed() < cooldown) {
            Action::Cooldown
        } else {
            let (tx, rx) = watch::channel(None);
            entry.inflight = Some(rx);
            Action::Dial(tx)
        }
    };

    match action {
        Action::Cooldown => VpnRotateResult {
            ok: true,
            from_cooldown: true,
            old_ip: None,
            new_ip: None,
            profile: None,
            latency_ms: None,
            error: None,
        },
        Action::Wait(mut rx) => loop {
            if let Some(result) = rx.borrow().clone() {
                return result;
            }
            if rx.changed().await.is_err() {
                return VpnRotateResult::failed("VPN rotation waiter interrupted");
            }
        },
        Action::Dial(tx) => {
            let guard = InflightGuard {
                key,
                tx: Some(tx),
                finished: false,
            };
            let result = perform_rotate_request(&rotate_url, reason, &regions, bearer_token.as_deref()).await;
            guard.finish(&result);
            result
        }
    }
}

async fn perform_rotate_request(
    rotate_url: &str,
    reason: &str,
    regions: &[String],
    bearer_token: Option<&str>,
) -> VpnRotateResult {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(ROTATE_TIMEOUT_SECS))
        .build()
    {
        Ok(c) => c,
        Err(err) => return VpnRotateResult::failed(err.to_string()),
    };

    let mut req = client
        .post(rotate_url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&json!({
            "reason": reason,
            "preferNearest": true,
            "sortBy": "latency",
            "preferredRegions": regions,
        }));
    if let Some(token) = bearer_token.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.bearer_auth(token);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => return VpnRotateResult::failed(err.to_string()),
    };

    let status = resp.status();
    if !status.is_success() {
        return VpnRotateResult::failed(format!("VPN rotator returned HTTP {}", status.as_u16()));
    }

    let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    let ok = body.get("ok").and_then(Value::as_bool) == Some(true);
    let pick_str = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| body.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let old_ip = pick_str(&["old_ip", "oldIp", "previous_ip"]).or_else(|| {
        body.pointer("/watchdog/rotations")
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|entry| entry.get("old_ip"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    let new_ip = pick_str(&["new_ip", "newIp", "exit_ip", "exitIp", "ip"]).or_else(|| {
        body.pointer("/watchdog/exit_ip")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    let profile = pick_str(&["profile", "new_profile", "server"]).or_else(|| {
        body.pointer("/watchdog/profile")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    let latency_ms = ["latency_ms", "latencyMs", "ping_ms"]
        .iter()
        .find_map(|k| body.get(*k).and_then(Value::as_i64));

    VpnRotateResult {
        ok,
        from_cooldown: false,
        old_ip,
        new_ip,
        profile,
        latency_ms,
        error: if ok {
            None
        } else {
            pick_str(&["error", "message"]).or_else(|| Some("VPN rotator reported ok=false".to_string()))
        },
    }
}

/// Test hook: clear recorded rotation history.
pub fn reset_vpn_rotation(pool_id: Option<&str>) {
    let mut guard = state_store().lock().unwrap_or_else(|e| e.into_inner());
    match pool_id {
        Some(id) => {
            guard.remove(id);
        }
        None => guard.clear(),
    }
}
