//! Sequential per-provider account rotation with persistent lockouts and
//! CodeBuddy's two-tier (0x free vs `<5%` paid credit) limit lock system.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};

use crate::services::storage::{now_iso, providers as provider_store, settings};

pub const MODEL_LOCK_PREFIX: &str = "modelLock_";
pub const MODEL_LOCK_ALL: &str = "modelLock___all";
pub const MODEL_LOCK_CODEBUDDY_FREE: &str = "modelLock___codebuddy_free";
pub const MODEL_LOCK_CODEBUDDY_PAID: &str = "modelLock___codebuddy_paid";

const BACKOFF_BASE_MS: i64 = 2_000;
const BACKOFF_MAX_MS: i64 = 5 * 60 * 1000;
const BACKOFF_MAX_LEVEL: i64 = 15;
const TRANSIENT_COOLDOWN_MS: i64 = 30_000;
const MAX_RATE_LIMIT_COOLDOWN_MS: i64 = 30 * 60 * 1000;
const AUTH_COOLDOWN_MS: i64 = 2 * 60 * 1000;
const DEFAULT_STICKY_LIMIT: i64 = 3;

#[derive(Clone, Debug)]
struct QuotaObservation {
    quotas: Value,
    observed_at_ms: i64,
}

#[derive(Clone, Debug)]
pub struct QuotaBlock {
    pub label: String,
    pub reset_at: String,
    pub reset_ms: i64,
}

#[derive(Clone, Debug)]
pub struct ParsedCodebuddyError {
    pub status: u16,
    pub message: String,
    pub resets_at_ms: Option<i64>,
    pub is_frequency_limit: bool,
}

#[derive(Clone, Debug)]
pub struct SelectionOutcome {
    pub connections: Vec<Value>,
    pub all_locked_retry_after: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FallbackDecision {
    pub should_fallback: bool,
    pub cooldown_ms: i64,
    pub new_backoff_level: Option<i64>,
}

fn quota_cache() -> &'static Mutex<HashMap<String, QuotaObservation>> {
    static CACHE: OnceLock<Mutex<HashMap<String, QuotaObservation>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rotation_cursors() -> &'static Mutex<HashMap<String, String>> {
    static CURSORS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CURSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn reset_rotation_cursors() {
    rotation_cursors().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn clear_quota_observations() {
    quota_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn invalidate_quota_observation(connection_id: &str) {
    if connection_id.is_empty() {
        return;
    }
    quota_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(connection_id);
}

/// Persist or clear `modelLock___codebuddy_paid` from a freshly fetched CodeBuddy quota payload.
pub async fn sync_codebuddy_paid_lock(connection_id: &str, provider: &str) {
    if connection_id.is_empty() || !is_codebuddy_provider(provider) {
        return;
    }
    let min_pct = codebuddy_paid_quota_min_pct();
    let Some(conn) = provider_store::get(connection_id).await.ok().flatten() else {
        return;
    };
    let existing = conn.get(MODEL_LOCK_CODEBUDDY_PAID).and_then(Value::as_str);
    if let Some(block) = find_connection_quota_block(connection_id, min_pct) {
        if existing != Some(block.reset_at.as_str()) {
            let mut patch = serde_json::Map::new();
            patch.insert(MODEL_LOCK_CODEBUDDY_PAID.into(), json!(block.reset_at));
            let _ = provider_store::update(connection_id, &Value::Object(patch)).await;
        }
    } else if let Some(pct) = get_connection_remaining_quota_pct(connection_id) {
        if pct < min_pct {
            // Lock even when upstream omits or returns a stale resetAt.
            if !is_codebuddy_tier_lock_active(&conn, "paid") {
                let until = DateTime::from_timestamp_millis(
                    Utc::now().timestamp_millis() + MAX_RATE_LIMIT_COOLDOWN_MS,
                )
                .unwrap_or_else(Utc::now)
                .to_rfc3339();
                let mut patch = serde_json::Map::new();
                patch.insert(MODEL_LOCK_CODEBUDDY_PAID.into(), json!(until));
                let _ = provider_store::update(connection_id, &Value::Object(patch)).await;
            }
        } else if existing.is_some() {
            let mut patch = serde_json::Map::new();
            patch.insert(MODEL_LOCK_CODEBUDDY_PAID.into(), Value::Null);
            let _ = provider_store::update(connection_id, &Value::Object(patch)).await;
        }
    }
}

pub fn prime_quota_observation(connection_id: &str, _provider: &str, quotas: &Value) {
    if connection_id.is_empty() || !quotas.is_object() {
        return;
    }
    let mut guard = quota_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(
        connection_id.to_string(),
        QuotaObservation {
            quotas: quotas.clone(),
            observed_at_ms: Utc::now().timestamp_millis(),
        },
    );
}

pub fn has_fresh_quota_observation(connection_id: &str, max_age_ms: i64) -> bool {
    if connection_id.is_empty() {
        return false;
    }
    let guard = quota_cache().lock().unwrap_or_else(|e| e.into_inner());
    let Some(obs) = guard.get(connection_id) else {
        return false;
    };
    Utc::now().timestamp_millis().saturating_sub(obs.observed_at_ms) <= max_age_ms
}

/// Minimum remaining quota percentage required before an account is skipped (default 5%).
pub fn quota_min_pct() -> f64 {
    std::env::var("QUOTA_MIN_PCT")
        .or_else(|_| std::env::var("CODEBUDDY_PAID_QUOTA_MIN_PCT"))
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 100.0)
        .unwrap_or(5.0)
}

pub fn codebuddy_paid_quota_min_pct() -> f64 {
    std::env::var("CODEBUDDY_PAID_QUOTA_MIN_PCT")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 100.0)
        .unwrap_or_else(quota_min_pct)
}

pub fn is_codebuddy_provider(provider_id: &str) -> bool {
    matches!(provider_id, "codebuddy-cn" | "codebuddy-intl" | "cbcn" | "cbai")
}

/// Providers whose connections are never locked on upstream errors or stale lock fields.
pub fn is_no_lock_provider(provider_id: &str) -> bool {
    provider_id.eq_ignore_ascii_case("nvidia")
}

fn is_exact_reset_provider(provider_id: &str) -> bool {
    matches!(
        provider_id,
        "antigravity" | "codebuddy-cn" | "codebuddy-intl" | "cbcn" | "cbai"
    )
}

/// True for vendor `credits` strings like `"x0.00 credits"` or `"0 credits"`.
pub fn is_codebuddy_free_credits(credits: &str) -> bool {
    let lower = credits.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    let Some(idx) = lower.find("credit") else {
        return false;
    };
    let prefix = lower[..idx].trim();
    let num_str = prefix
        .split_whitespace()
        .last()
        .unwrap_or(prefix)
        .trim_start_matches('x');
    num_str.parse::<f64>().is_ok_and(|v| v.is_finite() && v == 0.0)
}

fn bare_model_id(model_id: &str) -> &str {
    model_id.rsplit('/').next().unwrap_or(model_id).trim()
}

pub fn is_codebuddy_free_model_from_file(model_id: &str, path: &Path) -> bool {
    let bare = bare_model_id(model_id);
    if bare.is_empty() {
        return false;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let Some(models) = parsed.get("models").and_then(Value::as_array) else {
        return false;
    };
    let entry = models
        .iter()
        .find(|m| m.get("id").and_then(Value::as_str) == Some(bare))
        .or_else(|| {
            models.iter().find(|m| {
                m.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.eq_ignore_ascii_case(bare))
            })
        });
    entry
        .and_then(|e| e.get("credits"))
        .and_then(Value::as_str)
        .is_some_and(is_codebuddy_free_credits)
}

fn candidate_product_paths() -> Vec<PathBuf> {
    if let Ok(explicit) = std::env::var("ACC_PRODUCT_CONFIG_PATH")
        && !explicit.trim().is_empty()
    {
        return vec![PathBuf::from(explicit.trim())];
    }
    let mut paths = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home_path = PathBuf::from(&home);
        let mise_node = home_path.join(".local/share/mise/installs/node");
        if let Ok(entries) = std::fs::read_dir(&mise_node) {
            for entry in entries.flatten() {
                paths.push(
                    entry
                        .path()
                        .join("lib/node_modules/@tencent-ai/codebuddy-code/product.json"),
                );
            }
        }
        paths.push(home_path.join(".bun/install/global/node_modules/@tencent-ai/codebuddy-code/product.json"));
        paths.push(home_path.join(".codebuddy/product.json"));
    }
    paths.push(PathBuf::from(
        "/usr/local/lib/node_modules/@tencent-ai/codebuddy-code/product.json",
    ));
    paths.push(PathBuf::from(
        "/usr/lib/node_modules/@tencent-ai/codebuddy-code/product.json",
    ));
    paths
}

fn has_codebuddy_product_config() -> bool {
    candidate_product_paths().iter().any(|p| p.is_file())
}

pub fn is_codebuddy_free_model(model_id: &str) -> bool {
    if bare_model_id(model_id).is_empty() {
        return false;
    }
    for path in candidate_product_paths() {
        if path.is_file() {
            return is_codebuddy_free_model_from_file(model_id, &path);
        }
    }
    false
}

pub fn is_codebuddy_frequency_limit_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains("超出频率限制") || text.contains("限额") || lower.contains("frequency limit")
}

/// True for CodeBuddy credit / paid-quota exhaustion messages (HTTP 402, 403, or 429).
pub fn is_codebuddy_credit_exhausted_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("insufficient credit")
        || lower.contains("no credit")
        || lower.contains("out of credit")
        || lower.contains("credit exhausted")
        || lower.contains("credits exhausted")
        || lower.contains("quota exhausted")
        || lower.contains("quota exceeded")
        || lower.contains("insufficient quota")
        || lower.contains("resource package")
        || text.contains("余额不足")
        || text.contains("额度不足")
        || text.contains("积分不足")
        || text.contains("资源包")
}

fn parse_codebuddy_reset_ms(msg: &str) -> Option<i64> {
    // Look for "YYYY-MM-DD HH:MM:SS" optionally followed by "UTC+8" / "UTC+08:00".
    let bytes = msg.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    for i in 0..=bytes.len() - 19 {
        let slice = &msg[i..i + 19];
        if bytes[i + 4] == b'-'
            && bytes[i + 7] == b'-'
            && bytes[i + 10] == b' '
            && bytes[i + 13] == b':'
            && bytes[i + 16] == b':'
            && let Ok(naive) = NaiveDateTime::parse_from_str(slice, "%Y-%m-%d %H:%M:%S")
        {
            let rest = msg[i + 19..].trim_start();
            let offset_secs = parse_utc_offset_secs(rest).unwrap_or(8 * 3600);
            if let Some(tz) = FixedOffset::east_opt(offset_secs)
                && let Some(dt) = tz.from_local_datetime(&naive).single()
            {
                return Some(dt.timestamp_millis());
            }
        }
    }
    None
}

fn parse_utc_offset_secs(s: &str) -> Option<i32> {
    let upper = s.to_ascii_uppercase();
    let after = upper.strip_prefix("UTC")?;
    let sign = if after.starts_with('-') { -1 } else { 1 };
    let digits = after.trim_start_matches(['+', '-']);
    let mut parts = digits.split(|c: char| !c.is_ascii_digit() && c != ':');
    let token = parts.next()?.trim();
    if token.is_empty() {
        return None;
    }
    if let Some((h, m)) = token.split_once(':') {
        let hours: i32 = h.parse().ok()?;
        let mins: i32 = m.parse().ok()?;
        Some(sign * (hours * 3600 + mins * 60))
    } else {
        let hours: i32 = token.parse().ok()?;
        Some(sign * hours * 3600)
    }
}

/// Parse CodeBuddy error responses across direct JSON, SSE `data:` frames,
/// bare text, and `[429]: `-prefixed messages.
pub fn parse_codebuddy_error(body_text: &str) -> Option<ParsedCodebuddyError> {
    if body_text.trim().is_empty() {
        return None;
    }
    let mut msg = String::new();
    let mut code: Option<i64> = None;
    let mut saw_object = false;

    let extract = |data: &Value, saw_object: &mut bool, code: &mut Option<i64>, msg: &mut String| {
        if let Some(obj) = data.as_object() {
            *saw_object = true;
            if let Some(c) = obj.get("code").and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            }) {
                *code = Some(c);
            }
            let candidate = obj
                .get("msg")
                .or_else(|| obj.get("message"))
                .or_else(|| obj.get("error").and_then(|e| e.get("message")))
                .or_else(|| obj.get("error"))
                .and_then(Value::as_str);
            if let Some(s) = candidate
                && !s.is_empty()
            {
                *msg = s.to_string();
            }
        }
    };

    if let Ok(direct) = serde_json::from_str::<Value>(body_text) {
        extract(&direct, &mut saw_object, &mut code, &mut msg);
    }

    if msg.is_empty() && !saw_object {
        for line in body_text.lines() {
            let trimmed = line.trim();
            let Some(payload) = trimmed.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(payload) {
                extract(&parsed, &mut saw_object, &mut code, &mut msg);
            } else if msg.is_empty() {
                msg = payload.to_string();
            }
        }
    }

    if msg.is_empty() && !saw_object {
        msg = body_text.trim().to_string();
    }

    // Strip leading `[429]: ` style prefix if present.
    if let Some(rest) = msg.strip_prefix('[')
        && let Some(idx) = rest.find("]: ")
        && rest[..idx].chars().all(|c| c.is_ascii_digit())
    {
        msg = rest[idx + 3..].to_string();
    }

    if let Some(c) = code
        && matches!(c, 14015..=14017)
    {
        return Some(ParsedCodebuddyError {
            status: 403,
            message: if msg.is_empty() {
                format!("CodeBuddy account/license error ({c})")
            } else {
                msg
            },
            resets_at_ms: None,
            is_frequency_limit: false,
        });
    }

    let is_rate_code = code.is_some_and(|c| {
        matches!(
            c,
            6000..=6008 | 14001 | 14003 | 14012..=14014 | 14018 | 14019 | 14022..=14024 | 15001
        )
    });
    let is_freq_text = is_codebuddy_frequency_limit_text(&msg);
    if !is_rate_code && !is_freq_text {
        return None;
    }

    let resets_at_ms = parse_codebuddy_reset_ms(&msg);
    Some(ParsedCodebuddyError {
        status: 429,
        message: if msg.is_empty() {
            format!("CodeBuddy frequency limit ({})", code.unwrap_or(6004))
        } else {
            msg
        },
        resets_at_ms,
        is_frequency_limit: is_freq_text || code == Some(6004),
    })
}

fn parse_ts_ms(val: &Value) -> Option<i64> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(num) = trimmed.parse::<i64>() {
            return Some(if num > 100_000_000_000 { num } else { num * 1000 });
        }
        None
    } else {
        val.as_i64()
            .map(|num| if num > 100_000_000_000 { num } else { num * 1000 })
    }
}

fn row_remaining_pct(row: &Value) -> Option<f64> {
    if let Some(pct) = row.get("remainingPercentage").and_then(Value::as_f64)
        && pct.is_finite()
    {
        return if row.get("percentageIsUsed").and_then(Value::as_bool) == Some(true) {
            Some(100.0 - pct)
        } else {
            Some(pct)
        };
    }
    let total = row.get("total").and_then(Value::as_f64).unwrap_or(0.0);
    if total <= 0.0 || !total.is_finite() {
        return None;
    }
    if let Some(rem) = row.get("remaining").and_then(Value::as_f64)
        && rem.is_finite()
    {
        return Some((rem / total) * 100.0);
    }
    if let Some(used) = row.get("used").and_then(Value::as_f64)
        && used.is_finite()
    {
        return Some(((total - used) / total) * 100.0);
    }
    None
}

pub fn get_connection_remaining_quota_pct(connection_id: &str) -> Option<f64> {
    let obs = quota_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(connection_id)?
        .clone();
    let map = obs.quotas.as_object()?;
    let mut pooled_rem = 0.0f64;
    let mut pooled_total = 0.0f64;
    let mut pooled_max: Option<f64> = None;
    let mut saw_pooled = false;
    let mut hard_min: Option<f64> = None;

    for row in map.values() {
        if row.get("unlimited").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(pct) = row_remaining_pct(row) else {
            continue;
        };
        let clamped = pct.clamp(0.0, 100.0);
        if row.get("pooled").and_then(Value::as_bool) == Some(true) {
            saw_pooled = true;
            pooled_max = Some(pooled_max.map_or(clamped, |m| m.max(clamped)));
            let total = row.get("total").and_then(Value::as_f64).unwrap_or(0.0);
            let used = row.get("used").and_then(Value::as_f64).unwrap_or(0.0);
            if total > 0.0 {
                pooled_total += total;
                pooled_rem += (total - used).max(0.0);
            }
        } else {
            hard_min = Some(hard_min.map_or(clamped, |m| m.min(clamped)));
        }
    }

    let pooled_score = if saw_pooled {
        if pooled_total > 0.0 {
            Some((pooled_rem / pooled_total) * 100.0)
        } else {
            pooled_max
        }
    } else {
        None
    };

    match (pooled_score, hard_min) {
        (Some(p), Some(h)) => Some(p.min(h)),
        (Some(p), None) => Some(p),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    }
}

pub fn find_connection_quota_block(connection_id: &str, min_remaining_pct: f64) -> Option<QuotaBlock> {
    let obs = quota_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(connection_id)?
        .clone();
    let map = obs.quotas.as_object()?;
    let now_ms = Utc::now().timestamp_millis();

    let mut pooled: Vec<(&str, &Value)> = Vec::new();
    let mut hard: Vec<(&str, &Value)> = Vec::new();
    for (k, v) in map {
        if !v.is_object() || v.get("unlimited").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if v.get("pooled").and_then(Value::as_bool) == Some(true) {
            pooled.push((k.as_str(), v));
        } else {
            hard.push((k.as_str(), v));
        }
    }

    let fallback_reset_ms = obs.observed_at_ms + MAX_RATE_LIMIT_COOLDOWN_MS;
    let resolve_reset = |row: &Value| -> Option<(String, i64)> {
        if let Some(reset_ms) = row.get("resetAt").and_then(parse_ts_ms) {
            if reset_ms > now_ms {
                return DateTime::from_timestamp_millis(reset_ms).map(|dt| (dt.to_rfc3339(), reset_ms));
            }
            if obs.observed_at_ms > reset_ms && fallback_reset_ms > now_ms {
                return DateTime::from_timestamp_millis(fallback_reset_ms)
                    .map(|dt| (dt.to_rfc3339(), fallback_reset_ms));
            }
            return None;
        }
        if fallback_reset_ms > now_ms {
            return DateTime::from_timestamp_millis(fallback_reset_ms)
                .map(|dt| (dt.to_rfc3339(), fallback_reset_ms));
        }
        None
    };

    let latest_reset = |rows: &[(&str, &Value)]| -> Option<QuotaBlock> {
        let mut best: Option<QuotaBlock> = None;
        for (key, row) in rows {
            let Some((reset_at, reset_ms)) = resolve_reset(row) else {
                continue;
            };
            if best.as_ref().is_none_or(|b| reset_ms > b.reset_ms) {
                best = Some(QuotaBlock {
                    label: (*key).to_string(),
                    reset_at,
                    reset_ms,
                });
            }
        }
        best
    };

    let pooled_block = if !pooled.is_empty() {
        let mut rem_sum = 0.0f64;
        let mut total_sum = 0.0f64;
        let mut max_pct: Option<f64> = None;
        for (_, row) in &pooled {
            if let Some(p) = row_remaining_pct(row) {
                max_pct = Some(max_pct.map_or(p, |m| m.max(p)));
            }
            let total = row.get("total").and_then(Value::as_f64).unwrap_or(0.0);
            let used = row.get("used").and_then(Value::as_f64).unwrap_or(0.0);
            if total > 0.0 {
                total_sum += total;
                rem_sum += (total - used).max(0.0);
            }
        }
        let combined = if total_sum > 0.0 {
            Some((rem_sum / total_sum) * 100.0)
        } else {
            max_pct
        };
        if let Some(pct) = combined {
            let exhausted = if min_remaining_pct > 0.0 {
                pct < min_remaining_pct
            } else {
                pct <= 0.0
            };
            if exhausted { latest_reset(&pooled) } else { None }
        } else {
            None
        }
    } else {
        None
    };

    let mut hard_block: Option<QuotaBlock> = None;
    for (key, row) in &hard {
        let Some(pct) = row_remaining_pct(row) else {
            continue;
        };
        let exhausted = if min_remaining_pct > 0.0 {
            pct < min_remaining_pct
        } else {
            pct <= 0.0
        };
        if exhausted
            && let Some((reset_at, reset_ms)) = resolve_reset(row)
            && hard_block.as_ref().is_none_or(|b| reset_ms > b.reset_ms)
        {
            hard_block = Some(QuotaBlock {
                label: (*key).to_string(),
                reset_at,
                reset_ms,
            });
        }
    }

    match (pooled_block, hard_block) {
        (Some(p), Some(h)) => Some(if p.reset_ms >= h.reset_ms { p } else { h }),
        (Some(p), None) => Some(p),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    }
}

pub fn is_model_lock_active(conn: &Value, model: Option<&str>) -> bool {
    let now_ms = Utc::now().timestamp_millis();
    if let Some(rl) = conn.get("rateLimitedUntil").and_then(parse_ts_ms)
        && rl > now_ms
    {
        return true;
    }
    if let Some(all) = conn.get(MODEL_LOCK_ALL).and_then(parse_ts_ms)
        && all > now_ms
    {
        return true;
    }
    if let Some(m) = model {
        let key = format!("{MODEL_LOCK_PREFIX}{m}");
        if let Some(ml) = conn.get(&key).and_then(parse_ts_ms)
            && ml > now_ms
        {
            return true;
        }
    }
    false
}

pub fn get_codebuddy_tier_lock_until(conn: &Value, tier: &str) -> Option<String> {
    let key = if tier == "free" {
        MODEL_LOCK_CODEBUDDY_FREE
    } else {
        MODEL_LOCK_CODEBUDDY_PAID
    };
    let val = conn.get(key)?;
    let ms = parse_ts_ms(val)?;
    if ms > Utc::now().timestamp_millis() {
        DateTime::from_timestamp_millis(ms).map(|dt| dt.to_rfc3339())
    } else {
        None
    }
}

pub fn is_codebuddy_tier_lock_active(conn: &Value, tier: &str) -> bool {
    get_codebuddy_tier_lock_until(conn, tier).is_some()
}

pub fn is_conn_locked_for_request(provider_id: &str, conn: &Value, model: Option<&str>) -> bool {
    if is_no_lock_provider(provider_id) {
        return false;
    }
    if is_model_lock_active(conn, model) {
        return true;
    }
    if is_codebuddy_provider(provider_id)
        && let Some(m) = model
    {
        let is_free = is_codebuddy_free_model(m);
        if is_free {
            return is_codebuddy_tier_lock_active(conn, "free");
        }
        let min_pct = codebuddy_paid_quota_min_pct();
        let conn_id = conn.get("id").and_then(Value::as_str).unwrap_or("");
        if is_codebuddy_tier_lock_active(conn, "paid") {
            if let Some(live_pct) = get_connection_remaining_quota_pct(conn_id)
                && live_pct >= min_pct
            {
                return false;
            }
            return true;
        }
        if find_connection_quota_block(conn_id, min_pct).is_some() {
            return true;
        }
    } else if let Some(conn_id) = conn.get("id").and_then(Value::as_str)
        && find_connection_quota_block(conn_id, quota_min_pct()).is_some()
    {
        return true;
    }
    false
}

pub fn get_earliest_model_lock_until(conn: &Value) -> Option<String> {
    let now_ms = Utc::now().timestamp_millis();
    let mut earliest: Option<i64> = None;
    if let Some(map) = conn.as_object() {
        for (k, v) in map {
            if !k.starts_with(MODEL_LOCK_PREFIX) {
                continue;
            }
            if let Some(ms) = parse_ts_ms(v)
                && ms > now_ms
                && earliest.is_none_or(|e| ms < e)
            {
                earliest = Some(ms);
            }
        }
    }
    earliest.and_then(|ms| DateTime::from_timestamp_millis(ms).map(|dt| dt.to_rfc3339()))
}

pub fn format_retry_after(iso: &str) -> String {
    let Ok(dt) = DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let diff_ms = dt.timestamp_millis() - Utc::now().timestamp_millis();
    if diff_ms <= 0 {
        return "reset after 0s".to_string();
    }
    let total_sec = (diff_ms + 999) / 1000;
    let h = total_sec / 3600;
    let m = (total_sec % 3600) / 60;
    let s = total_sec % 60;
    let mut parts = Vec::new();
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 {
        parts.push(format!("{m}m"));
    }
    if s > 0 || parts.is_empty() {
        parts.push(format!("{s}s"));
    }
    format!("reset after {}", parts.join(" "))
}

fn failure_count(conn: &Value) -> i64 {
    let count = conn.get("rateLimitCount").and_then(Value::as_i64).unwrap_or(0).max(0);
    if conn.get("lastRateLimitAt").is_some_and(|v| !v.is_null()) && count == 0 {
        1
    } else {
        count
    }
}

fn base_sort_key(conn: &Value) -> (i64, String, String) {
    let priority = conn.get("priority").and_then(Value::as_i64).unwrap_or(999);
    let created = conn.get("createdAt").and_then(Value::as_str).unwrap_or("").to_string();
    let id = conn.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    (priority, created, id)
}

/// Select and order active, unlocked connections for `provider_id`.
///
/// - `round-robin`: advances sequentially `1 -> 2 -> 3 -> ... -> 1` using a
///   per-provider cursor + `stickyRoundRobinLimit`, never repeating Account 1
///   before the remaining accounts have been used.
/// - `fill-first`: ranks by `(failure_count, priority, remaining_quota_pct DESC)`.
///   Once Account 1 is locked, Account 2 takes over cleanly until its lock expires.
pub async fn select_ordered_connections(
    provider_alias: &str,
    provider_id: &str,
    model: Option<&str>,
) -> SelectionOutcome {
    let mut all = provider_store::list_by_provider(provider_id).await.unwrap_or_default();
    if all.is_empty() && provider_alias != provider_id {
        all = provider_store::list_by_provider(provider_alias)
            .await
            .unwrap_or_default();
    }
    if all.is_empty() {
        return SelectionOutcome {
            connections: Vec::new(),
            all_locked_retry_after: None,
            last_error: None,
        };
    }

    crate::services::quota::prime_connections_if_needed(&all, provider_id).await;

    let is_cb = is_codebuddy_provider(provider_id);
    let is_cb_free = is_cb && model.is_some_and(is_codebuddy_free_model);
    let is_cb_paid = is_cb && model.is_some() && !is_cb_free;
    let min_pct = if is_cb_paid {
        codebuddy_paid_quota_min_pct()
    } else {
        quota_min_pct()
    };

    let mut available: Vec<Value> = Vec::new();
    for conn in &all {
        if is_conn_locked_for_request(provider_id, conn, model) {
            if is_cb_paid
                && let Some(conn_id) = conn.get("id").and_then(Value::as_str)
                && let Some(block) = find_connection_quota_block(conn_id, min_pct)
                && conn.get(MODEL_LOCK_CODEBUDDY_PAID).and_then(Value::as_str) != Some(block.reset_at.as_str())
            {
                let patch = json!({ MODEL_LOCK_CODEBUDDY_PAID: block.reset_at });
                let _ = provider_store::update(conn_id, &patch).await;
            }
            continue;
        }
        available.push(conn.clone());
    }

    if available.is_empty() {
        let mut expiries: Vec<String> = Vec::new();
        for conn in &all {
            if is_cb_free {
                if let Some(u) =
                    get_codebuddy_tier_lock_until(conn, "free").or_else(|| get_earliest_model_lock_until(conn))
                {
                    expiries.push(u);
                }
            } else if is_cb_paid {
                if let Some(u) =
                    get_codebuddy_tier_lock_until(conn, "paid").or_else(|| get_earliest_model_lock_until(conn))
                {
                    expiries.push(u);
                }
            } else if let Some(u) = get_earliest_model_lock_until(conn) {
                expiries.push(u);
            }
            if !is_cb_free
                && let Some(conn_id) = conn.get("id").and_then(Value::as_str)
                && let Some(block) = find_connection_quota_block(conn_id, min_pct)
            {
                expiries.push(block.reset_at);
            }
        }
        expiries.sort();
        let last_error = all
            .first()
            .and_then(|c| c.get("lastError"))
            .and_then(Value::as_str)
            .map(str::to_string);
        return SelectionOutcome {
            connections: Vec::new(),
            all_locked_retry_after: expiries.into_iter().next(),
            last_error,
        };
    }

    let settings_val = settings::read().await.ok();
    let strategy_obj = settings_val
        .as_ref()
        .and_then(|s| s.get("providerStrategies"))
        .and_then(|m| m.get(provider_id));
    let strategy = strategy_obj
        .and_then(|o| o.get("fallbackStrategy"))
        .or_else(|| settings_val.as_ref().and_then(|s| s.get("fallbackStrategy")))
        .and_then(Value::as_str)
        .unwrap_or("fill-first");

    if strategy == "round-robin" {
        let sticky_limit = strategy_obj
            .and_then(|o| o.get("stickyRoundRobinLimit"))
            .or_else(|| settings_val.as_ref().and_then(|s| s.get("stickyRoundRobinLimit")))
            .and_then(Value::as_i64)
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_STICKY_LIMIT);

        all.sort_by_key(base_sort_key);
        available.sort_by_key(base_sort_key);

        let last_id = rotation_cursors()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(provider_id)
            .cloned()
            .or_else(|| {
                all.iter()
                    .filter(|c| c.get("lastUsedAt").and_then(Value::as_str).is_some())
                    .max_by(|a, b| {
                        a.get("lastUsedAt")
                            .and_then(Value::as_str)
                            .cmp(&b.get("lastUsedAt").and_then(Value::as_str))
                    })
                    .and_then(|c| c.get("id").and_then(Value::as_str).map(str::to_string))
            });

        let chosen_idx = if let Some(ref lid) = last_id {
            if let Some(pos) = available
                .iter()
                .position(|c| c.get("id").and_then(Value::as_str) == Some(lid))
            {
                let count = available[pos]
                    .get("consecutiveUseCount")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if count < sticky_limit {
                    pos
                } else {
                    (pos + 1) % available.len()
                }
            } else {
                // Previous account is locked/unavailable; advance to the next index in `all`
                // and wrap around to index 0 only after the end.
                let all_pos = all
                    .iter()
                    .position(|c| c.get("id").and_then(Value::as_str) == Some(lid))
                    .unwrap_or(0);
                let mut found = 0usize;
                for offset in 1..=all.len() {
                    let cand_id = all[(all_pos + offset) % all.len()].get("id").and_then(Value::as_str);
                    if let Some(p) = available
                        .iter()
                        .position(|c| c.get("id").and_then(Value::as_str) == cand_id)
                    {
                        found = p;
                        break;
                    }
                }
                found
            }
        } else {
            0
        };

        available.rotate_left(chosen_idx);
        if let Some(chosen) = available.first()
            && let Some(chosen_id) = chosen.get("id").and_then(Value::as_str)
        {
            let prev_count = chosen.get("consecutiveUseCount").and_then(Value::as_i64).unwrap_or(0);
            let new_count = if last_id.as_deref() == Some(chosen_id) && prev_count < sticky_limit {
                prev_count + 1
            } else {
                1
            };
            rotation_cursors()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(provider_id.to_string(), chosen_id.to_string());
            let _ = provider_store::update(
                chosen_id,
                &json!({
                    "lastUsedAt": now_iso(),
                    "consecutiveUseCount": new_count,
                }),
            )
            .await;
        }
    } else {
        // fill-first: prefer fewer strikes, then priority, then higher remaining quota.
        available.sort_by(|a, b| {
            let fa = failure_count(a);
            let fb = failure_count(b);
            if fa != fb {
                return fa.cmp(&fb);
            }
            let pa = a.get("priority").and_then(Value::as_i64).unwrap_or(999);
            let pb = b.get("priority").and_then(Value::as_i64).unwrap_or(999);
            if pa != pb {
                return pa.cmp(&pb);
            }
            let qa = a
                .get("id")
                .and_then(Value::as_str)
                .and_then(get_connection_remaining_quota_pct);
            let qb = b
                .get("id")
                .and_then(Value::as_str)
                .and_then(get_connection_remaining_quota_pct);
            match (qa, qb) {
                (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => base_sort_key(a).cmp(&base_sort_key(b)),
            }
        });
    }

    SelectionOutcome {
        connections: available,
        all_locked_retry_after: None,
        last_error: None,
    }
}

fn get_quota_cooldown(backoff_level: i64) -> i64 {
    let shift = (backoff_level - 1).clamp(0, 20) as u32;
    let cd = BACKOFF_BASE_MS.saturating_mul(1i64 << shift);
    cd.min(BACKOFF_MAX_MS)
}

pub fn check_fallback_error(status: u16, error_text: &str, backoff_level: i64, provider_id: &str) -> FallbackDecision {
    let lower = error_text.to_ascii_lowercase();

    for rule in [
        "rate limit",
        "too many requests",
        "quota exceeded",
        "quota exhausted",
        "insufficient quota",
        "insufficient credit",
        "credit balance is too low",
        "reached the limit",
        "monthly_request_count",
        "freeusagelimiterror",
        "at capacity",
        "over capacity",
        "no capacity",
        "out of capacity",
        "capacity limit reached",
        "overloaded",
    ] {
        if lower.contains(rule) {
            let next = (backoff_level + 1).min(BACKOFF_MAX_LEVEL);
            let cooldown_ms = if lower.contains("monthly_request_count") {
                MAX_RATE_LIMIT_COOLDOWN_MS
            } else {
                get_quota_cooldown(next)
            };
            return FallbackDecision {
                should_fallback: true,
                cooldown_ms,
                new_backoff_level: Some(next),
            };
        }
    }

    if provider_id == "codebuddy-intl"
        && (lower.contains("request illegal") || lower.contains("conversation id missing"))
    {
        let next = (backoff_level + 1).min(BACKOFF_MAX_LEVEL);
        return FallbackDecision {
            should_fallback: true,
            cooldown_ms: get_quota_cooldown(next),
            new_backoff_level: Some(next),
        };
    }

    for non_lock in [
        "invalid sse response",
        "invalid json response",
        "returned non-sse",
        "failed to convert streaming response",
        "request validation failed",
        "unsupported parameter",
    ] {
        if lower.contains(non_lock) {
            return FallbackDecision {
                should_fallback: false,
                cooldown_ms: 0,
                new_backoff_level: None,
            };
        }
    }

    match status {
        401..=404 => FallbackDecision {
            should_fallback: true,
            cooldown_ms: AUTH_COOLDOWN_MS,
            new_backoff_level: None,
        },
        429 => {
            let next = (backoff_level + 1).min(BACKOFF_MAX_LEVEL);
            FallbackDecision {
                should_fallback: true,
                cooldown_ms: get_quota_cooldown(next),
                new_backoff_level: Some(next),
            }
        }
        400..=499 => FallbackDecision {
            should_fallback: false,
            cooldown_ms: 0,
            new_backoff_level: None,
        },
        _ => FallbackDecision {
            should_fallback: true,
            cooldown_ms: TRANSIENT_COOLDOWN_MS,
            new_backoff_level: None,
        },
    }
}

/// Lock an account/model (or CodeBuddy free/paid tier) after an upstream error.
pub async fn mark_account_unavailable(
    connection: &Value,
    status: u16,
    error_text: &str,
    provider_id: &str,
    model: Option<&str>,
    resets_at_ms: Option<i64>,
) -> FallbackDecision {
    let Some(conn_id) = connection.get("id").and_then(Value::as_str) else {
        return FallbackDecision {
            should_fallback: false,
            cooldown_ms: 0,
            new_backoff_level: None,
        };
    };
    let conn_name = connection
        .get("name")
        .or_else(|| connection.get("email"))
        .and_then(Value::as_str)
        .unwrap_or(conn_id);

    if is_no_lock_provider(provider_id) {
        crate::services::console_log::push(format!(
            "[WARN] [AUTH] {} | {} | {conn_name} skipped account lock [{status}] (no-lock provider)",
            provider_id.to_ascii_uppercase(),
            model.unwrap_or("all")
        ));
        return FallbackDecision {
            should_fallback: true,
            cooldown_ms: 0,
            new_backoff_level: None,
        };
    }

    let is_cb = is_codebuddy_provider(provider_id);
    let is_cb_freq = is_cb && status == 429 && is_codebuddy_frequency_limit_text(error_text);
    let is_cb_free = model.is_some_and(is_codebuddy_free_model);
    let has_cb_catalog = has_codebuddy_product_config();
    // Without product.json on disk (e.g. prod VPS), we cannot tell free vs paid
    // models by catalog metadata; still lock the free tier when CodeBuddy sends a
    // frequency limit so we stop hammering the limited account.
    let mark_cb_free_lock = is_cb_freq && (is_cb_free || !has_cb_catalog);

    if is_cb_freq && !mark_cb_free_lock {
        crate::services::console_log::push(format!(
            "[WARN] [AUTH] {} | {} | {conn_name} frequency limit on paid/unknown model - account stays usable",
            provider_id.to_ascii_uppercase(),
            model.unwrap_or("(none)")
        ));
        return FallbackDecision {
            should_fallback: true,
            cooldown_ms: 0,
            new_backoff_level: None,
        };
    }

    let backoff_level = connection.get("backoffLevel").and_then(Value::as_i64).unwrap_or(0);
    let now_ms = Utc::now().timestamp_millis();
    let decision = if let Some(reset_ms) = resets_at_ms
        && reset_ms > now_ms
    {
        let raw_cd = reset_ms - now_ms;
        let cd = if is_exact_reset_provider(provider_id) {
            raw_cd
        } else {
            raw_cd.min(MAX_RATE_LIMIT_COOLDOWN_MS)
        };
        FallbackDecision {
            should_fallback: true,
            cooldown_ms: cd,
            new_backoff_level: Some(0),
        }
    } else {
        check_fallback_error(status, error_text, backoff_level, provider_id)
    };

    if !decision.should_fallback {
        return decision;
    }

    let lock_key = match model {
        Some(m) if !m.is_empty() => format!("{MODEL_LOCK_PREFIX}{m}"),
        _ => MODEL_LOCK_ALL.to_string(),
    };
    let lock_until = DateTime::from_timestamp_millis(now_ms + decision.cooldown_ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339();
    let reason: String = error_text.chars().take(200).collect();
    let is_cb_paid_quota = is_cb
        && !is_cb_freq
        && model.is_some()
        && !is_cb_free
        && (status == 429
            || (matches!(status, 402 | 403) && is_codebuddy_credit_exhausted_text(error_text)));

    let mut patch = serde_json::Map::new();
    patch.insert(lock_key.clone(), json!(lock_until));
    patch.insert("lastError".into(), json!(reason));
    patch.insert("errorCode".into(), json!(status));
    patch.insert("lastErrorAt".into(), json!(now_iso()));
    patch.insert(
        "backoffLevel".into(),
        json!(decision.new_backoff_level.unwrap_or(backoff_level)),
    );

    let auth_type = connection
        .get("authType")
        .and_then(Value::as_str)
        .unwrap_or("oauth");
    let should_observe_quota = is_cb_paid_quota
        || ((status == 429 || status == 402 || is_codebuddy_credit_exhausted_text(error_text))
            && crate::services::quota::is_usage_eligible(provider_id, auth_type, None));

    if mark_cb_free_lock {
        patch.insert(MODEL_LOCK_CODEBUDDY_FREE.into(), json!(lock_until));
    } else if is_cb_paid_quota {
        invalidate_quota_observation(conn_id);
        patch.insert(MODEL_LOCK_CODEBUDDY_PAID.into(), json!(lock_until));
        let cid = conn_id.to_string();
        laravel::task::spawn(async move {
            crate::services::quota::observe_connection_quota(&cid).await;
        });
    } else {
        let count = connection.get("rateLimitCount").and_then(Value::as_i64).unwrap_or(0) + 1;
        if model.is_none() || matches!(status, 401..=403) {
            patch.insert("testStatus".into(), json!("unavailable"));
        }
        patch.insert("rateLimitCount".into(), json!(count));
        patch.insert("lastRateLimitAt".into(), json!(now_ms));
        if should_observe_quota {
            invalidate_quota_observation(conn_id);
            let cid = conn_id.to_string();
            laravel::task::spawn(async move {
                crate::services::quota::observe_connection_quota(&cid).await;
            });
        }
    }

    let _ = provider_store::update(conn_id, &Value::Object(patch)).await;
    crate::services::console_log::push(format!(
        "[WARN] [AUTH] {} | {} | {conn_name} locked {lock_key} for {}s [{status}]",
        provider_id.to_ascii_uppercase(),
        model.unwrap_or("all"),
        decision.cooldown_ms / 1000
    ));
    decision
}

/// Clear matching locks and error state on a successful upstream response.
pub async fn record_account_success(connection: &Value, provider_id: &str, model: Option<&str>) {
    let Some(conn_id) = connection.get("id").and_then(Value::as_str) else {
        return;
    };
    rotation_cursors()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(provider_id.to_string(), conn_id.to_string());

    let mut patch = serde_json::Map::new();
    patch.insert("lastUsedAt".into(), json!(now_iso()));

    let cb_tier_key = if is_codebuddy_provider(provider_id) {
        model.map(|m| {
            if is_codebuddy_free_model(m) {
                MODEL_LOCK_CODEBUDDY_FREE
            } else {
                MODEL_LOCK_CODEBUDDY_PAID
            }
        })
    } else {
        None
    };

    let now_ms = Utc::now().timestamp_millis();
    let mut had_lock_or_err = connection.get("testStatus").and_then(Value::as_str) == Some("unavailable")
        || connection.get("lastError").is_some_and(|v| !v.is_null());

    if let Some(obj) = connection.as_object() {
        for (k, v) in obj {
            if !k.starts_with(MODEL_LOCK_PREFIX) {
                continue;
            }
            let clear = model.is_some_and(|m| k == &format!("{MODEL_LOCK_PREFIX}{m}"))
                || k == MODEL_LOCK_ALL
                || cb_tier_key.is_some_and(|tk| k == tk)
                || parse_ts_ms(v).is_some_and(|ms| ms <= now_ms);
            if clear {
                patch.insert(k.clone(), Value::Null);
                had_lock_or_err = true;
            }
        }
    }

    if had_lock_or_err {
        patch.insert("testStatus".into(), json!("active"));
        patch.insert("lastError".into(), Value::Null);
        patch.insert("errorCode".into(), Value::Null);
        patch.insert("backoffLevel".into(), json!(0));
        patch.insert("rateLimitCount".into(), json!(0));
    }

    let _ = provider_store::update(conn_id, &Value::Object(patch)).await;
}
