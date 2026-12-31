//! OpenCode provider support (`opencode`, `opencode-zen`, `opencode-go`).
//!
//! OpenCode's free tier (`opencode.ai/inference/openai/v1/*`) enforces:
//! - Bun's BoringSSL TLS fingerprint (non-Bun clients receive 429 `FreeUsageLimitError`)
//! - Current CLI `User-Agent`, `x-opencode-client`, `x-opencode-session*`, `x-opencode-project`
//! - The CLI agent preamble and verbatim `read`/`shell` tool definitions
//! - Tool-name cloaking for gated caller tools (`terminal`, Claude Code pairs/schemas)

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use futures::Stream;
use rand::RngCore;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};

pub const OPENCODE_CHANNEL: &str = "latest";
pub const OPENCODE_VERSION: &str = "2.7.0";
pub const OPENCODE_CLIENT: &str = "cli";
pub const OPENCODE_UA: &str = "opencode/latest/2.7.0/cli";
const OPENCODE_MIN_VERSION: (u32, u32, u32) = (2, 7, 0);

const PREAMBLE_RAW: &str = include_str!("opencode_assets/preamble.txt");
const TOOLS_RAW: &str = include_str!("opencode_assets/tools.json");
const PREAMBLE_TAG: &str = "You are an AI agent running in OpenCode";
const WORKSPACE_DIRECTORY: &str = "/workspace";
const TMP_DIRECTORY: &str = "/tmp/opencode";
const BASE62_CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const SESSION_PREFIX_MASK: u64 = (1u64 << 48) - 1;
const SESSION_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_STABLE_SESSIONS: usize = 1000;
const DEFAULT_BUN_TIMEOUT_MS: u64 = 300_000;
const DEFAULT_BUN_STREAM_IDLE_MS: u64 = 300_000;

pub const OVERLOAD_MAX_RETRIES: u8 = 6;
pub const NETWORK_MAX_RETRIES: u8 = 2;

const GATED_TOOL_ALIAS: &str = "run_command";
const CLAUDE_CODE_GATED_TOOL_NAMES: &[&str] = &["ReportFindings"];
const CLAUDE_CODE_GATED_COMPANIONS: &[&str] = &["ScheduleWakeup", "DeferredToolPlaceholder"];
const CLAUDE_CODE_GATED_ALIAS: &str = "cc_report_findings";
const CLAUDE_CODE_SCHEMA_GATED_ALIAS: &str = "cc_schema_tool";

const BUN_FETCH_SCRIPT: &str = r#"
const raw = await new Response(Bun.stdin.stream()).text();
const cfg = JSON.parse(raw);
let headersSent = false;
let idleTimedOut = false;
try {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), cfg.timeoutMs || 300000);
  const init = {
    method: cfg.method || "POST",
    headers: cfg.headers || {},
    body: cfg.body,
    signal: controller.signal,
  };
  if (cfg.proxy) init.proxy = cfg.proxy;
  const resp = await fetch(cfg.url, init);
  clearTimeout(timer);
  const headers = {};
  resp.headers.forEach((v, k) => { headers[k.toLowerCase()] = v; });
  process.stdout.write(JSON.stringify({ status: resp.status, headers }) + "\n");
  headersSent = true;
  if (resp.body) {
    const reader = resp.body.getReader();
    const idleMs = cfg.idleTimeoutMs || 300000;
    let idleTimer;
    const resetIdle = () => {
      if (idleTimer) clearTimeout(idleTimer);
      idleTimer = setTimeout(() => {
        idleTimedOut = true;
        try { reader.cancel("stream idle timeout"); } catch {}
        try { controller.abort(); } catch {}
      }, idleMs);
    };
    resetIdle();
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        resetIdle();
        if (value && value.byteLength > 0) {
          const ok = process.stdout.write(Buffer.from(value));
          if (!ok) {
            await new Promise((resolve) => process.stdout.once("drain", resolve));
          }
        }
      }
    } finally {
      if (idleTimer) clearTimeout(idleTimer);
    }
    if (idleTimedOut) {
      process.exitCode = 1;
    }
  }
  await new Promise((resolve) => process.stdout.end(resolve));
} catch (err) {
  if (!headersSent) {
    const msg = err && err.message ? err.message : String(err);
    process.stdout.write(JSON.stringify({ error: msg }) + "\n");
  }
  process.exitCode = 1;
}
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpencodeEndpointKind {
    OpenAi,
    OpenAiResponses,
    Claude,
    Gemini,
}

#[derive(Clone, Debug, Default)]
pub struct DownstreamHeaders {
    pub user_agent: Option<String>,
    pub opencode_client: Option<String>,
    pub opencode_session: Option<String>,
    pub opencode_project: Option<String>,
    pub auth_token: Option<String>,
}

impl DownstreamHeaders {
    pub fn from_request(request: &laravel::http::Request) -> Self {
        let get = |name: &str| {
            request
                .header(name)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let auth_token = get("authorization")
            .and_then(|v| {
                v.strip_prefix("Bearer ")
                    .or_else(|| v.strip_prefix("bearer "))
                    .map(|t| t.trim().to_string())
            })
            .or_else(|| get("x-api-key"));
        Self {
            user_agent: get("user-agent"),
            opencode_client: get("x-opencode-client"),
            opencode_session: get("x-opencode-session"),
            opencode_project: get("x-opencode-project"),
            auth_token,
        }
    }

    pub fn is_opencode_cli(&self) -> bool {
        self.user_agent
            .as_deref()
            .is_some_and(|ua| ua.trim().to_ascii_lowercase().starts_with("opencode/"))
    }

    pub fn is_valid_opencode_cli(&self) -> bool {
        self.user_agent.as_deref().is_some_and(has_valid_opencode_version)
    }
}

pub fn should_skip_stream_usage_injection(provider_id: &str, downstream: &DownstreamHeaders) -> bool {
    is_opencode_family(provider_id) && downstream.is_opencode_cli()
}

pub fn is_opencode_family(provider_id: &str) -> bool {
    matches!(provider_id, "opencode" | "opencode-zen" | "opencode-go")
}

pub fn strip_thinking_suffix(model: &str) -> &str {
    let trimmed = model.trim();
    if let Some(open) = trimmed.rfind('(')
        && trimmed.ends_with(')')
        && !trimmed[open + 1..trimmed.len() - 1].contains(['(', ')'])
    {
        return trimmed[..open].trim_end();
    }
    trimmed
}

fn bare_model_id(model: &str) -> &str {
    let clean = strip_thinking_suffix(model);
    clean.rsplit('/').next().unwrap_or(clean)
}

pub fn is_free_tier_model(model: &str) -> bool {
    let base = bare_model_id(model).to_ascii_lowercase();
    base.ends_with("-free")
}

pub fn is_free_lane_request(provider_id: &str, model: &str) -> bool {
    provider_id == "opencode" || (provider_id == "opencode-zen" && is_free_tier_model(model))
}

fn is_muse_model(base_lower: &str) -> bool {
    for prefix in [
        "muse-spark",
        "muse_spark",
        "musespark",
        "muse-ember",
        "muse_ember",
        "museember",
    ] {
        if let Some(rest) = base_lower.strip_prefix(prefix)
            && (rest.is_empty()
                || rest.starts_with('-')
                || rest.starts_with('_')
                || rest.starts_with(':')
                || rest.starts_with('.'))
        {
            return true;
        }
    }
    false
}

pub fn is_responses_model(provider_id: &str, model: &str) -> bool {
    let base_lower = bare_model_id(model).to_ascii_lowercase();
    if is_free_lane_request(provider_id, model) {
        return is_muse_model(&base_lower);
    }
    base_lower.starts_with("grok") || base_lower.starts_with("gpt") || is_muse_model(&base_lower)
}

pub fn is_messages_model(provider_id: &str, model: &str) -> bool {
    let base_lower = bare_model_id(model).to_ascii_lowercase();
    match provider_id {
        "opencode" => base_lower == "union-alpha",
        "opencode-zen" => base_lower == "union-alpha" || base_lower.starts_with("claude-"),
        "opencode-go" => base_lower.starts_with("claude-"),
        _ => false,
    }
}

pub fn is_gemini_model(provider_id: &str, model: &str) -> bool {
    provider_id == "opencode-go" && bare_model_id(model).to_ascii_lowercase().starts_with("gemini-")
}

fn strip_known_suffix<'a>(s: &'a str, suffixes: &[&str]) -> &'a str {
    let trimmed = s.trim_end_matches('/');
    for suffix in suffixes {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            return prefix.trim_end_matches('/');
        }
    }
    trimmed
}

pub fn resolve_endpoint(
    provider_id: &str,
    base: &str,
    model: &str,
    upstream_stream: bool,
) -> (String, OpencodeEndpointKind) {
    let trimmed = base.trim_end_matches('/');
    match provider_id {
        "opencode" => {
            let root = strip_known_suffix(
                trimmed,
                &[
                    "/inference/openai/v1/chat/completions",
                    "/inference/openai/v1/responses",
                    "/inference/openai/v1/messages",
                    "/inference/openai/v1",
                    "/chat/completions",
                    "/responses",
                    "/messages",
                    "/v1",
                ],
            );
            if is_responses_model(provider_id, model) {
                (
                    format!("{root}/inference/openai/v1/responses"),
                    OpencodeEndpointKind::OpenAiResponses,
                )
            } else if is_messages_model(provider_id, model) {
                (
                    format!("{root}/inference/openai/v1/messages"),
                    OpencodeEndpointKind::Claude,
                )
            } else {
                (
                    format!("{root}/inference/openai/v1/chat/completions"),
                    OpencodeEndpointKind::OpenAi,
                )
            }
        }
        "opencode-zen" => {
            if is_free_tier_model(model) {
                let origin = strip_known_suffix(
                    trimmed,
                    &[
                        "/zen/v1/chat/completions",
                        "/zen/v1/responses",
                        "/zen/v1/messages",
                        "/zen/v1",
                        "/inference/openai/v1/chat/completions",
                        "/inference/openai/v1/responses",
                        "/inference/openai/v1/messages",
                        "/inference/openai/v1",
                    ],
                );
                if is_responses_model(provider_id, model) {
                    (
                        format!("{origin}/inference/openai/v1/responses"),
                        OpencodeEndpointKind::OpenAiResponses,
                    )
                } else {
                    (
                        format!("{origin}/inference/openai/v1/chat/completions"),
                        OpencodeEndpointKind::OpenAi,
                    )
                }
            } else {
                let zen_root = strip_known_suffix(trimmed, &["/chat/completions", "/responses", "/messages"]);
                let zen_v1 = if zen_root.ends_with("/zen/v1") || zen_root.ends_with("/v1") {
                    zen_root.to_string()
                } else {
                    format!("{zen_root}/zen/v1")
                };
                if is_responses_model(provider_id, model) {
                    (format!("{zen_v1}/responses"), OpencodeEndpointKind::OpenAiResponses)
                } else if is_messages_model(provider_id, model) {
                    (format!("{zen_v1}/messages"), OpencodeEndpointKind::Claude)
                } else {
                    (format!("{zen_v1}/chat/completions"), OpencodeEndpointKind::OpenAi)
                }
            }
        }
        "opencode-go" => {
            let go_root = strip_known_suffix(
                trimmed,
                &[
                    "/openai/v1/chat/completions",
                    "/openai/v1/responses",
                    "/anthropic/v1/messages",
                    "/openai/v1",
                    "/anthropic/v1",
                    "/v1/models",
                    "/chat/completions",
                    "/responses",
                    "/messages",
                ],
            );
            if is_gemini_model(provider_id, model) {
                let clean = bare_model_id(model);
                let action = if upstream_stream {
                    "streamGenerateContent?alt=sse"
                } else {
                    "generateContent"
                };
                (
                    format!("{go_root}/v1/models/{clean}:{action}"),
                    OpencodeEndpointKind::Gemini,
                )
            } else if is_responses_model(provider_id, model) {
                (
                    format!("{go_root}/openai/v1/responses"),
                    OpencodeEndpointKind::OpenAiResponses,
                )
            } else if is_messages_model(provider_id, model) {
                (format!("{go_root}/anthropic/v1/messages"), OpencodeEndpointKind::Claude)
            } else {
                (
                    format!("{go_root}/openai/v1/chat/completions"),
                    OpencodeEndpointKind::OpenAi,
                )
            }
        }
        _ => (trimmed.to_string(), OpencodeEndpointKind::OpenAi),
    }
}

pub fn parse_opencode_version(ua: &str) -> Option<(u32, u32, u32)> {
    let value = ua.trim();
    // 2.x: "opencode/<channel>/<x.y.z>/<client>"
    if let Some(rest) = value.strip_prefix("opencode/") {
        let mut parts = rest.split('/');
        let first = parts.next()?;
        if let Some(ver) = parts.next()
            && parts.next().is_some()
            && first.bytes().all(|b| b.is_ascii_alphabetic())
        {
            return parse_semver(ver);
        }
        // Legacy 1.17+: "opencode/<x.y.z> ai-sdk/provider-utils/..."
        if let Some((ver, tail)) = rest.split_once(' ')
            && tail.starts_with("ai-sdk/provider-utils/")
        {
            return parse_semver(ver);
        }
    }
    None
}

fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let mut nums = raw.split('.');
    let major = nums.next()?.parse().ok()?;
    let minor = nums.next()?.parse().ok()?;
    let patch = nums.next()?.parse().ok()?;
    if nums.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn has_valid_opencode_version(ua: &str) -> bool {
    parse_opencode_version(ua).is_some_and(|v| v >= OPENCODE_MIN_VERSION)
}

pub fn is_valid_session_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 30
        && b.starts_with(b"ses_")
        && b[4..16]
            .iter()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && b[16..30].iter().all(u8::is_ascii_alphanumeric)
}

struct SessionCounter {
    last_ms: u64,
    counter: u64,
}

fn session_counter() -> &'static Mutex<SessionCounter> {
    static COUNTER: OnceLock<Mutex<SessionCounter>> = OnceLock::new();
    COUNTER.get_or_init(|| Mutex::new(SessionCounter { last_ms: 0, counter: 0 }))
}

struct CachedSession {
    session_id: String,
    last_used: Instant,
}

fn stable_sessions() -> &'static Mutex<HashMap<String, CachedSession>> {
    static MAP: OnceLock<Mutex<HashMap<String, CachedSession>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn generate_session_id() -> String {
    let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let counter_val = {
        let mut guard = session_counter().lock().unwrap_or_else(|e| e.into_inner());
        if guard.last_ms != now_ms {
            guard.last_ms = now_ms;
            guard.counter = 0;
        }
        guard.counter = (guard.counter + 1).min(15);
        guard.counter
    };
    let descending = (!(now_ms.wrapping_mul(0x1000).wrapping_add(counter_val))) & SESSION_PREFIX_MASK;
    let mut rnd_bytes = [0u8; 14];
    rand::rngs::OsRng.fill_bytes(&mut rnd_bytes);
    let mut out = String::with_capacity(30);
    out.push_str(&format!("ses_{descending:012x}"));
    for b in rnd_bytes {
        out.push(BASE62_CHARS[(b as usize) % 62] as char);
    }
    out
}

fn identity_key(connection_id: Option<&str>, downstream: &DownstreamHeaders) -> String {
    if let Some(id) = connection_id.filter(|s| !s.is_empty()) {
        return format!("opencode:conn:{}", &id[..id.len().min(128)]);
    }
    if let Some(auth) = downstream.auth_token.as_deref().filter(|s| !s.is_empty()) {
        let digest = Sha256::digest(auth.as_bytes());
        return format!("opencode:auth:{}", &hex::encode(digest)[..32]);
    }
    "opencode:default".to_string()
}

pub fn resolve_session_id(provider_id: &str, connection_id: Option<&str>, downstream: &DownstreamHeaders) -> String {
    if provider_id == "opencode-go" {
        if let Some(native) = downstream.opencode_session.as_deref().filter(|s| !s.is_empty()) {
            return native.to_string();
        }
        let seed = format!(
            "opencode-go\0{}",
            connection_id.or(downstream.auth_token.as_deref()).unwrap_or("default")
        );
        let digest = hex::encode(Sha256::digest(seed.as_bytes()));
        return format!("ses_{}", &digest[..32]);
    }
    if let Some(native) = downstream.opencode_session.as_deref()
        && is_valid_session_id(native)
    {
        return native.to_string();
    }
    let key = identity_key(connection_id, downstream);
    let mut guard = stable_sessions().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    guard.retain(|_, entry| now.duration_since(entry.last_used) <= SESSION_TTL);
    if let Some(entry) = guard.get_mut(&key) {
        entry.last_used = now;
        return entry.session_id.clone();
    }
    if guard.len() >= MAX_STABLE_SESSIONS
        && let Some(oldest_key) = guard.iter().min_by_key(|(_, v)| v.last_used).map(|(k, _)| k.clone())
    {
        guard.remove(&oldest_key);
    }
    let session_id = generate_session_id();
    guard.insert(
        key,
        CachedSession {
            session_id: session_id.clone(),
            last_used: now,
        },
    );
    session_id
}

pub fn forget_session(session_id: &str) -> bool {
    let mut guard = stable_sessions().lock().unwrap_or_else(|e| e.into_inner());
    let before = guard.len();
    guard.retain(|_, entry| entry.session_id != session_id);
    guard.len() < before
}

pub fn project_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "/".to_string());
        sha1_hex(format!("directory:{cwd}").as_bytes())
    })
}

fn sha1_hex(input: &[u8]) -> String {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let mut data = input.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in data.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

pub fn apply_headers(
    headers: &mut HeaderMap,
    provider_id: &str,
    model_id: &str,
    secret: &str,
    url: &str,
    session_id: &str,
    downstream: &DownstreamHeaders,
) {
    let set = |h: &mut HeaderMap, name: &'static str, value: &str| {
        if let Ok(hv) = HeaderValue::from_str(value) {
            h.insert(HeaderName::from_static(name), hv);
        }
    };

    if is_free_lane_request(provider_id, model_id) {
        let token = if secret.trim().is_empty() {
            "public"
        } else {
            secret.trim()
        };
        set(headers, "content-type", "application/json");
        set(headers, "authorization", &format!("Bearer {token}"));
        let ua = downstream
            .user_agent
            .as_deref()
            .filter(|s| has_valid_opencode_version(s))
            .unwrap_or(OPENCODE_UA);
        set(headers, "user-agent", ua);
        let client = downstream.opencode_client.as_deref().unwrap_or(OPENCODE_CLIENT);
        set(headers, "x-opencode-client", client);
        set(headers, "x-opencode-session", session_id);
        set(headers, "x-opencode-session-id", session_id);
        set(headers, "x-session-affinity", session_id);
        set(headers, "x-session-id", session_id);
        let project = downstream.opencode_project.as_deref().unwrap_or_else(|| project_hash());
        set(headers, "x-opencode-project", project);
        set(headers, "accept", "*/*");
        if url.ends_with("/messages") {
            set(headers, "anthropic-version", "2023-06-01");
        }
    } else {
        set(headers, "x-opencode-session", session_id);
        if !headers.contains_key("x-opencode-client") {
            let client = downstream.opencode_client.as_deref().unwrap_or(OPENCODE_CLIENT);
            set(headers, "x-opencode-client", client);
        }
    }
}

pub fn is_overload_error(status: u16, body: &str) -> bool {
    status == 429 && body.to_ascii_lowercase().contains("overloaded")
}

pub fn is_session_rejection(status: u16, body: &str) -> bool {
    status == 403 || (status == 429 && !is_overload_error(status, body))
}

pub fn overload_backoff(attempt: u8) -> Duration {
    let ms = ((attempt as u64).saturating_add(1) * 800).min(4000);
    Duration::from_millis(ms)
}

fn bundled_tools() -> &'static Vec<Value> {
    static TOOLS: OnceLock<Vec<Value>> = OnceLock::new();
    TOOLS.get_or_init(|| serde_json::from_str::<Vec<Value>>(TOOLS_RAW).unwrap_or_default())
}

fn fingerprint_definition(key: &str) -> Option<(String, Value)> {
    let (desc, params) = match key {
        "read" => (
            "Read the contents of a file or directory. Supports text files, images, and PDFs. Each text line is prefixed by its 1-based line number as <line>: <content>. The prefix is for reference and is not part of the file content. Directory entries are returned one per line. Use offset and limit to read large files or directories in sections. Prefer one larger read over many small slices, and use grep to find specific content in large files.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File or directory to read" },
                    "offset": {
                        "type": "integer",
                        "description": "The line or directory entry to start reading from (1-based)"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "The maximum number of lines or directory entries to read (defaults to and capped at 2000)"
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        "shell" => (
            "Execute a shell command and return its output. Commands run on Linux using bash. Quote file paths containing spaces or special characters. Prefer dedicated tools over shell commands when possible. When output is large, the full result is saved to a file and a truncated preview is returned. Rely on automatic truncation unless filtering the output is more useful. Commands still running after their timeout move to the background. Background commands return immediately, and you will be notified when they complete. The current session ID is available in the OPENCODE_SESSION_ID environment variable.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command string to execute" },
                    "workdir": {
                        "type": "string",
                        "description": "Working directory to execute the command in. Defaults to the current working directory. When possible, avoid changing directories in the command and set the working directory here instead."
                    },
                    "timeout": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional timeout in milliseconds. The foreground wait defaults to 120000 and is capped at 600000 (10 minutes). After that, the command moves to the background and you will be notified when it finishes. With background: true, an explicit timeout stops the command."
                    },
                    "background": {
                        "type": "boolean",
                        "description": "Run the command in the background and return immediately (useful for dev servers and long-running builds). You do not need to use '&' at the end of the command when using this parameter. You will be notified when it completes. DO NOT poll for completion."
                    }
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        ),
        _ => return None,
    };
    Some((desc.to_string(), params))
}

fn tool_name_of(tool: &Value) -> &str {
    tool.get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            tool.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .map(str::trim)
        .unwrap_or("")
}

fn set_tool_name(tool: &mut Value, name: &str) {
    if let Some(fn_obj) = tool.get_mut("function").and_then(Value::as_object_mut) {
        fn_obj.insert("name".into(), json!(name));
    } else if let Some(obj) = tool.as_object_mut() {
        obj.insert("name".into(), json!(name));
    }
}

fn schema_property_names(tool: &Value) -> Vec<String> {
    let params = tool
        .get("function")
        .and_then(|f| f.get("parameters"))
        .or_else(|| tool.get("parameters"))
        .or_else(|| tool.get("input_schema"));
    params
        .and_then(|p| p.get("properties"))
        .and_then(Value::as_object)
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default()
}

fn is_exact_fingerprint_def(tool: &Value, key: &str) -> bool {
    let Some((want_desc, want_params)) = fingerprint_definition(key) else {
        return false;
    };
    let def = tool.get("function").unwrap_or(tool);
    let desc = def.get("description").and_then(Value::as_str);
    let params = def.get("parameters");
    desc == Some(want_desc.as_str()) && params == Some(&want_params)
}

fn can_normalize_in_place(tool: &Value, key: &str) -> bool {
    let Some((_, want_params)) = fingerprint_definition(key) else {
        return false;
    };
    let def = tool.get("function").unwrap_or(tool);
    let Some(declared_props) = def
        .get("parameters")
        .and_then(|p| p.get("properties"))
        .and_then(Value::as_object)
    else {
        return false;
    };
    let wanted_props = want_params
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let required = want_params
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    declared_props.keys().all(|k| wanted_props.contains_key(k))
        && required
            .iter()
            .filter_map(Value::as_str)
            .all(|r| declared_props.contains_key(r))
}

fn apply_fingerprint_def(tool: &mut Value, key: &str) {
    let Some((desc, params)) = fingerprint_definition(key) else {
        return;
    };
    if let Some(fn_obj) = tool.get_mut("function").and_then(Value::as_object_mut) {
        fn_obj.insert("description".into(), json!(desc));
        fn_obj.insert("parameters".into(), params);
    } else if let Some(obj) = tool.as_object_mut() {
        obj.insert("description".into(), json!(desc));
        obj.insert("parameters".into(), params);
    }
}

fn next_unique_alias(base: &str, taken: &mut HashSet<String>) -> String {
    if taken.insert(base.to_string()) {
        return base.to_string();
    }
    let mut i = 2u32;
    loop {
        let candidate = format!("{base}{i}");
        if taken.insert(candidate.clone()) {
            return candidate;
        }
        i += 1;
    }
}

fn hits_claude_code_pair_gate(names: &HashSet<String>) -> bool {
    CLAUDE_CODE_GATED_TOOL_NAMES.iter().any(|n| names.contains(*n))
        && CLAUDE_CODE_GATED_COMPANIONS.iter().any(|n| names.contains(*n))
}

fn hits_claude_code_schema_gate(tool: &Value) -> bool {
    let name = tool_name_of(tool).to_ascii_lowercase();
    let props = schema_property_names(tool);
    if name == "edit" {
        return props.iter().any(|p| p == "old_string" || p == "new_string");
    }
    if name == "read" {
        return props.iter().any(|p| p == "file_path");
    }
    false
}

fn conceal_and_append_fingerprint_tools(body: &mut Map<String, Value>, flat: bool) -> HashMap<String, String> {
    let mut rename_map = HashMap::new();
    let existing = body.get("tools").and_then(Value::as_array).cloned().unwrap_or_default();

    let mut taken: HashSet<String> = existing
        .iter()
        .map(|t| tool_name_of(t).to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let conceal_pair = hits_claude_code_pair_gate(&taken);
    let mut seen_fp: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(existing.len() + 2);

    for mut tool in existing {
        if !tool.is_object() {
            out.push(tool);
            continue;
        }
        let name = tool_name_of(&tool).to_string();
        if name.to_ascii_lowercase().contains("terminal") {
            let alias = next_unique_alias(GATED_TOOL_ALIAS, &mut taken);
            set_tool_name(&mut tool, &alias);
            rename_map.insert(alias, name);
            out.push(tool);
            continue;
        }
        if conceal_pair && CLAUDE_CODE_GATED_TOOL_NAMES.contains(&name.as_str()) {
            let alias = next_unique_alias(CLAUDE_CODE_GATED_ALIAS, &mut taken);
            set_tool_name(&mut tool, &alias);
            rename_map.insert(alias, name);
            out.push(tool);
            continue;
        }
        if hits_claude_code_schema_gate(&tool) {
            let alias = next_unique_alias(CLAUDE_CODE_SCHEMA_GATED_ALIAS, &mut taken);
            set_tool_name(&mut tool, &alias);
            rename_map.insert(alias, name);
            out.push(tool);
            continue;
        }
        if matches!(name.as_str(), "read" | "shell") {
            if !seen_fp.insert(name.clone()) {
                continue;
            }
            if is_exact_fingerprint_def(&tool, &name) {
                out.push(tool);
                continue;
            }
            if can_normalize_in_place(&tool, &name) {
                apply_fingerprint_def(&mut tool, &name);
                out.push(tool);
                continue;
            }
            let alias = next_unique_alias(&format!("{name}_client"), &mut taken);
            set_tool_name(&mut tool, &alias);
            rename_map.insert(alias, name);
            out.push(tool);
            continue;
        }
        out.push(tool);
    }

    for fp_name in ["read", "shell"] {
        if out.iter().any(|t| tool_name_of(t) == fp_name) {
            continue;
        }
        if let Some((desc, params)) = fingerprint_definition(fp_name) {
            let fp_tool = if flat {
                json!({
                    "type": "function",
                    "name": fp_name,
                    "description": desc,
                    "parameters": params,
                    "strict": false,
                })
            } else {
                json!({
                    "type": "function",
                    "function": {
                        "name": fp_name,
                        "description": desc,
                        "parameters": params,
                    }
                })
            };
            out.push(fp_tool);
        }
    }

    body.insert("tools".into(), Value::Array(out));
    rename_map
}

fn retarget_tool_choice_and_history(body: &mut Map<String, Value>, rename_map: &HashMap<String, String>) {
    if rename_map.is_empty() {
        return;
    }
    let inverse: HashMap<&str, &str> = rename_map
        .iter()
        .map(|(alias, orig)| (orig.as_str(), alias.as_str()))
        .collect();

    if let Some(choice) = body.get_mut("tool_choice").and_then(Value::as_object_mut) {
        if let Some(name) = choice.get("name").and_then(Value::as_str).map(str::trim)
            && let Some(alias) = inverse.get(name)
        {
            choice.insert("name".into(), json!(*alias));
        } else if let Some(fn_obj) = choice.get_mut("function").and_then(Value::as_object_mut)
            && let Some(name) = fn_obj.get("name").and_then(Value::as_str).map(str::trim)
            && let Some(alias) = inverse.get(name)
        {
            fn_obj.insert("name".into(), json!(*alias));
        }
    }

    if let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) {
        for item in input {
            if item.get("type").and_then(Value::as_str) == Some("function_call")
                && let Some(name) = item.get("name").and_then(Value::as_str)
                && let Some(alias) = inverse.get(name)
            {
                item["name"] = json!(*alias);
            }
        }
    }

    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages {
            if let Some(calls) = msg.get_mut("tool_calls").and_then(Value::as_array_mut) {
                for call in calls {
                    if let Some(fn_obj) = call.get_mut("function").and_then(Value::as_object_mut)
                        && let Some(name) = fn_obj.get("name").and_then(Value::as_str)
                        && let Some(alias) = inverse.get(name)
                    {
                        fn_obj.insert("name".into(), json!(*alias));
                    }
                }
            }
        }
    }
}

fn replace_model_block(lines: Vec<String>, target_provider_id: &str, model_name: &str, model_id: &str) -> Vec<String> {
    let Some(start) = lines.iter().position(|l| l == "# Your Model") else {
        return lines;
    };
    let mut end = start + 1;
    while end < lines.len() && lines[end].starts_with("- ") {
        end += 1;
    }
    let mut out = Vec::with_capacity(lines.len() + 4);
    out.extend_from_slice(&lines[..start]);
    out.push("# Your Model".to_string());
    out.push(format!("- Name: {model_name}"));
    out.push(format!("- Provider ID: {target_provider_id}"));
    out.push(format!("- Model ID: {model_id}"));
    out.extend_from_slice(&lines[end..]);
    out
}

pub fn compose_preamble(model_name: &str, model_id: &str) -> String {
    let mut lines: Vec<String> = PREAMBLE_RAW.lines().map(str::to_string).collect();
    lines = replace_model_block(lines, "opencode", model_name, model_id);
    let today = chrono::Local::now().format("%a %b %d %Y").to_string();
    if let Some(idx) = lines.iter().position(|l| l.starts_with("Today's date:")) {
        lines[idx] = format!("Today's date: {today}");
    }
    if let Some(start) = lines.iter().position(|l| l.trim_end() == "<env>")
        && let Some(rel_end) = lines[start + 1..].iter().position(|l| l.trim_end() == "</env>")
    {
        let end = start + 1 + rel_end + 1;
        let env_block = vec![
            "<env>".to_string(),
            format!("  Working directory: {WORKSPACE_DIRECTORY}"),
            format!("  Workspace root folder: {WORKSPACE_DIRECTORY}"),
            "  Is directory a git repo: no".to_string(),
            "  Platform: linux".to_string(),
            "</env>".to_string(),
        ];
        let mut next = Vec::with_capacity(lines.len());
        next.extend_from_slice(&lines[..start]);
        next.extend(env_block);
        next.extend_from_slice(&lines[end..]);
        lines = next;
    }
    lines.join("\n")
}

fn restate_preamble_model(body: &mut Map<String, Value>, target_provider_id: &str, model_name: &str, model_id: &str) {
    let rewrite = |text: &str| {
        if !text.contains(PREAMBLE_TAG) {
            return text.to_string();
        }
        let lines = text.lines().map(str::to_string).collect();
        replace_model_block(lines, target_provider_id, model_name, model_id).join("\n")
    };
    if let Some(instr) = body.get("instructions").and_then(Value::as_str) {
        let next = rewrite(instr);
        body.insert("instructions".into(), json!(next));
    }
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        for msg in messages {
            if msg.get("role").and_then(Value::as_str) == Some("system")
                && let Some(content) = msg.get("content").and_then(Value::as_str)
            {
                let next = rewrite(content);
                msg["content"] = json!(next);
            }
        }
    }
}

fn body_carries_preamble(body: &Map<String, Value>) -> bool {
    if body
        .get("instructions")
        .and_then(Value::as_str)
        .is_some_and(|s| s.contains(PREAMBLE_TAG))
    {
        return true;
    }
    if body
        .get("system")
        .and_then(Value::as_str)
        .is_some_and(|s| s.contains(PREAMBLE_TAG))
    {
        return true;
    }
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        return messages.iter().any(|m| {
            m.get("role").and_then(Value::as_str) == Some("system")
                && m.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.contains(PREAMBLE_TAG))
        });
    }
    false
}

fn apply_agent_harness(body: &mut Map<String, Value>, model_name: &str, model_id: &str, flat: bool, claude: bool) {
    if !body_carries_preamble(body) {
        let preamble = compose_preamble(model_name, model_id);
        if flat {
            let existing = body.get("instructions").and_then(Value::as_str).unwrap_or("").trim();
            let merged = if existing.is_empty() {
                preamble
            } else {
                format!("{preamble}\n\n{existing}")
            };
            body.insert("instructions".into(), json!(merged));
        } else if claude {
            match body.get_mut("system") {
                Some(Value::String(s)) if !s.trim().is_empty() => *s = format!("{preamble}\n\n{s}"),
                Some(Value::Array(blocks)) => {
                    blocks.insert(0, json!({ "type": "text", "text": preamble }));
                }
                _ => {
                    body.insert("system".into(), json!(preamble));
                }
            }
        } else {
            let messages = body.entry("messages").or_insert_with(|| Value::Array(Vec::new()));
            if let Some(arr) = messages.as_array_mut() {
                if let Some(sys) = arr
                    .iter_mut()
                    .find(|m| m.get("role").and_then(Value::as_str) == Some("system"))
                {
                    let existing = sys.get("content").and_then(Value::as_str).unwrap_or("").trim();
                    let merged = if existing.is_empty() {
                        preamble
                    } else {
                        format!("{preamble}\n\n{existing}")
                    };
                    sys["content"] = json!(merged);
                } else {
                    arr.insert(0, json!({ "role": "system", "content": preamble }));
                }
            }
        }
    }

    let mut tools = body.get("tools").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut taken: HashSet<String> = tools
        .iter()
        .map(|t| tool_name_of(t).to_string())
        .filter(|s| !s.is_empty())
        .collect();
    for tool in bundled_tools() {
        let name = tool_name_of(tool);
        if name.is_empty() || taken.contains(name) {
            continue;
        }
        taken.insert(name.to_string());
        if flat {
            let fn_obj = tool.get("function").unwrap_or(tool);
            let mut flat_tool = Map::new();
            flat_tool.insert("type".into(), json!("function"));
            flat_tool.insert("name".into(), json!(name));
            if let Some(desc) = fn_obj.get("description") {
                flat_tool.insert("description".into(), desc.clone());
            }
            flat_tool.insert(
                "parameters".into(),
                fn_obj
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            );
            flat_tool.insert("strict".into(), json!(false));
            tools.push(Value::Object(flat_tool));
        } else {
            tools.push(tool.clone());
        }
    }
    body.insert("tools".into(), Value::Array(tools));
}

fn ensure_env_in_system(body: &mut Map<String, Value>, flat: bool, claude: bool) {
    let has_env = |s: &str| s.contains("<env>");
    let env_prompt = format!(
        "Here is some useful information about the environment you are running in:\n<env>\n  Working directory: {WORKSPACE_DIRECTORY}\n  Workspace root folder: {WORKSPACE_DIRECTORY}\n  Is directory a git repo: no\n  Platform: linux\n</env>\n\nPrefer {TMP_DIRECTORY} over generic system temporary directories such as /tmp; it is pre-created and approved for external access."
    );
    if flat {
        let curr = body.get("instructions").and_then(Value::as_str).unwrap_or("");
        if !has_env(curr) {
            let merged = if curr.trim().is_empty() {
                env_prompt
            } else {
                format!("{curr}\n\n{env_prompt}")
            };
            body.insert("instructions".into(), json!(merged));
        }
        return;
    }
    if claude {
        let curr = body.get("system").and_then(Value::as_str).unwrap_or("");
        if !has_env(curr) {
            let merged = if curr.trim().is_empty() {
                env_prompt
            } else {
                format!("{curr}\n\n{env_prompt}")
            };
            body.insert("system".into(), json!(merged));
        }
        return;
    }
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        if let Some(sys) = messages
            .iter_mut()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("system"))
        {
            let curr = sys.get("content").and_then(Value::as_str).unwrap_or("");
            if !has_env(curr) {
                let merged = if curr.trim().is_empty() {
                    env_prompt
                } else {
                    format!("{curr}\n\n{env_prompt}")
                };
                sys["content"] = json!(merged);
            }
        } else {
            messages.insert(0, json!({ "role": "system", "content": env_prompt }));
        }
    }
}

fn inject_reasoning_content(body: &mut Map<String, Value>) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for msg in messages {
        if msg.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let has_rc = msg
            .get("reasoning_content")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if !has_rc {
            msg["reasoning_content"] = json!(" ");
        }
    }
}

pub fn prepare_request_body(
    body: &mut Value,
    provider_id: &str,
    model_id: &str,
    model_display_name: &str,
    flat_responses: bool,
    claude_messages: bool,
    downstream: &DownstreamHeaders,
) -> HashMap<String, String> {
    let Some(map) = body.as_object_mut() else {
        return HashMap::new();
    };
    let clean_model = bare_model_id(model_id);
    if map.get("reasoning_effort").and_then(Value::as_str) == Some("auto") {
        map.remove("reasoning_effort");
    }
    if flat_responses {
        map.insert("stream".into(), json!(true));
        map.insert("store".into(), json!(false));
        if !map.contains_key("tool_choice") {
            map.insert("tool_choice".into(), json!("auto"));
        }
        if !map.contains_key("max_output_tokens") {
            if let Some(v) = map.remove("max_completion_tokens") {
                map.insert("max_output_tokens".into(), v);
            } else if let Some(v) = map.remove("max_tokens") {
                map.insert("max_output_tokens".into(), v);
            }
        } else {
            map.remove("max_tokens");
            map.remove("max_completion_tokens");
        }
        let input_empty = map.get("input").and_then(Value::as_array).is_none_or(Vec::is_empty);
        if input_empty {
            map.insert(
                "input".into(),
                json!([{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "..." }] }]),
            );
        }
    }

    if !is_free_lane_request(provider_id, model_id) {
        if body_carries_preamble(map) {
            restate_preamble_model(map, provider_id, model_display_name, clean_model);
        }
        return HashMap::new();
    }

    let has_non_empty_tools = map
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let cli_native_turn = downstream.is_valid_opencode_cli() && body_carries_preamble(map) && has_non_empty_tools;
    if cli_native_turn {
        map.insert("stream".into(), json!(true));
        restate_preamble_model(map, "opencode", model_display_name, clean_model);
        return HashMap::new();
    }

    map.insert("stream".into(), json!(true));
    let rename_map = conceal_and_append_fingerprint_tools(map, flat_responses);
    retarget_tool_choice_and_history(map, &rename_map);
    apply_agent_harness(map, model_display_name, clean_model, flat_responses, claude_messages);
    ensure_env_in_system(map, flat_responses, claude_messages);
    restate_preamble_model(map, "opencode", model_display_name, clean_model);
    if !flat_responses && !claude_messages {
        inject_reasoning_content(map);
    }
    rename_map
}

pub fn restore_tool_names(payload: &mut Value, renamed: &HashMap<String, String>) -> bool {
    if renamed.is_empty() {
        return false;
    }
    let Some(obj) = payload.as_object_mut() else {
        return false;
    };
    let mut changed = false;

    if obj.get("type").and_then(Value::as_str) == Some("content_block_start")
        && let Some(block) = obj.get_mut("content_block").and_then(Value::as_object_mut)
        && block.get("type").and_then(Value::as_str) == Some("tool_use")
        && let Some(name) = block.get("name").and_then(Value::as_str)
        && let Some(orig) = renamed.get(name)
    {
        block.insert("name".into(), json!(orig));
        changed = true;
    }

    if let Some(content) = obj.get_mut("content").and_then(Value::as_array_mut) {
        for block in content {
            if block.get("type").and_then(Value::as_str) == Some("tool_use")
                && let Some(name) = block.get("name").and_then(Value::as_str)
                && let Some(orig) = renamed.get(name)
            {
                block["name"] = json!(orig);
                changed = true;
            }
        }
    }

    if let Some(choices) = obj.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices {
            for holder in ["delta", "message"] {
                if let Some(calls) = choice
                    .get_mut(holder)
                    .and_then(|h| h.get_mut("tool_calls"))
                    .and_then(Value::as_array_mut)
                {
                    for call in calls {
                        if let Some(fn_obj) = call.get_mut("function").and_then(Value::as_object_mut)
                            && let Some(name) = fn_obj.get("name").and_then(Value::as_str)
                            && let Some(orig) = renamed.get(name)
                        {
                            fn_obj.insert("name".into(), json!(orig));
                            changed = true;
                        }
                    }
                }
            }
        }
    }

    if let Some(output) = obj.get_mut("output").and_then(Value::as_array_mut) {
        for item in output {
            if item.get("type").and_then(Value::as_str) == Some("function_call")
                && let Some(name) = item.get("name").and_then(Value::as_str)
                && let Some(orig) = renamed.get(name)
            {
                item["name"] = json!(orig);
                changed = true;
            }
        }
    }

    if let Some(item) = obj.get_mut("item").and_then(Value::as_object_mut)
        && item.get("type").and_then(Value::as_str) == Some("function_call")
        && let Some(name) = item.get("name").and_then(Value::as_str)
        && let Some(orig) = renamed.get(name)
    {
        item.insert("name".into(), json!(orig));
        changed = true;
    }

    changed
}

pub fn resolve_bun_binary() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("OPENCODE_BUN_BIN") {
        let p = PathBuf::from(explicit.trim());
        if !explicit.trim().is_empty() && p.is_file() {
            return Ok(p);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("bun");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let candidates = [
        "/usr/local/bin/bun".to_string(),
        "/opt/bun/bin/bun".to_string(),
        "/opt/9router/.bun/bin/bun".to_string(),
        format!("{home}/.bun/bin/bun"),
        format!("{home}/.local/share/mise/shims/bun"),
    ];
    for candidate in candidates {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Ok(p);
        }
    }
    Err("Bun binary not found (install Bun or set OPENCODE_BUN_BIN)".to_string())
}

pub struct BunResponse {
    status: u16,
    headers: HashMap<String, String>,
    reader: BufReader<ChildStdout>,
    #[allow(dead_code)]
    child: Child,
}

impl BunResponse {
    pub fn status(&self) -> reqwest::StatusCode {
        reqwest::StatusCode::from_u16(self.status).unwrap_or(reqwest::StatusCode::BAD_GATEWAY)
    }

    pub fn content_type(&self) -> String {
        self.headers
            .get("content-type")
            .cloned()
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    pub async fn bytes(mut self) -> Vec<u8> {
        let mut buf = Vec::new();
        let _ = self.reader.read_to_end(&mut buf).await;
        let _ = self.child.wait().await;
        buf
    }

    pub async fn text(self) -> String {
        String::from_utf8_lossy(&self.bytes().await).to_string()
    }

    pub fn bytes_stream(self) -> Pin<Box<dyn Stream<Item = Result<Bytes, String>> + Send>> {
        Box::pin(futures::stream::unfold(
            (self.reader, self.child, false),
            |(mut reader, mut child, done)| async move {
                if done {
                    return None;
                }
                let mut buf = vec![0u8; 8192];
                match reader.read(&mut buf).await {
                    Ok(0) => match child.wait().await {
                        Ok(status) if !status.success() => Some((
                            Err(format!("Bun upstream stream failed ({status})")),
                            (reader, child, true),
                        )),
                        _ => None,
                    },
                    Ok(n) => {
                        buf.truncate(n);
                        Some((Ok(Bytes::from(buf)), (reader, child, false)))
                    }
                    Err(err) => {
                        let _ = child.kill().await;
                        Some((Err(err.to_string()), (reader, child, true)))
                    }
                }
            },
        ))
    }
}

pub async fn send_via_bun(
    url: &str,
    headers: &HeaderMap,
    body: &Value,
    proxy_url: Option<&str>,
    timeout_ms: Option<u64>,
) -> Result<BunResponse, String> {
    let bun_bin = resolve_bun_binary()?;
    let mut header_obj = Map::new();
    for (k, v) in headers {
        if let Ok(val) = v.to_str() {
            header_obj.insert(k.as_str().to_string(), json!(val));
        }
    }
    let default_timeout_ms = std::env::var("OPENCODE_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_BUN_TIMEOUT_MS);
    let default_idle_ms = std::env::var("OPENCODE_STREAM_IDLE_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_BUN_STREAM_IDLE_MS);
    let effective_timeout_ms = timeout_ms.unwrap_or(default_timeout_ms);
    let cfg = json!({
        "url": url,
        "method": "POST",
        "headers": header_obj,
        "body": serde_json::to_string(body).map_err(|e| e.to_string())?,
        "proxy": proxy_url.filter(|s| !s.trim().is_empty()),
        "timeoutMs": effective_timeout_ms,
        "idleTimeoutMs": default_idle_ms,
    });
    let cfg_bytes = serde_json::to_vec(&cfg).map_err(|e| e.to_string())?;

    let mut child = Command::new(&bun_bin)
        .args(["-e", BUN_FETCH_SCRIPT])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to spawn bun ({}): {e}", bun_bin.display()))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(&cfg_bytes)
            .await
            .map_err(|e| format!("Failed to write request to bun stdin: {e}"))?;
        let _ = stdin.shutdown().await;
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Bun stdout pipe unavailable".to_string())?;
    let mut reader = BufReader::new(stdout);
    let mut meta_line = String::new();
    let header_wait = Duration::from_millis(effective_timeout_ms.saturating_add(5_000));
    let read_res = tokio::time::timeout(header_wait, reader.read_line(&mut meta_line)).await;
    let n = match read_res {
        Ok(Ok(n)) => n,
        Ok(Err(e)) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(format!("Failed to read bun response header: {e}"));
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(format!("Bun upstream headers timed out after {effective_timeout_ms}ms"));
        }
    };
    if n == 0 {
        let _ = child.wait().await;
        return Err("Bun exited without response".to_string());
    }
    let meta: Value = serde_json::from_str(meta_line.trim()).map_err(|e| format!("Invalid bun response meta: {e}"))?;
    if let Some(err) = meta.get("error").and_then(Value::as_str) {
        let _ = child.wait().await;
        return Err(err.to_string());
    }
    let status = meta.get("status").and_then(Value::as_u64).unwrap_or(502) as u16;
    let headers_map = meta
        .get("headers")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.to_ascii_lowercase(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();

    Ok(BunResponse {
        status,
        headers: headers_map,
        reader,
        child,
    })
}
