use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine;
use reqwest::{Method, StatusCode, multipart};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::http::handlers::observability::export_backup_value;
use crate::services::storage::{kv, now_iso, settings};

const STATUS_SCOPE: &str = "auto_backup";
const STATUS_KEY: &str = "status";
const MAX_BACKUP_BYTES: usize = 45 * 1024 * 1024;
const MIN_INTERVAL_HOURS: u64 = 1;
const MAX_INTERVAL_HOURS: u64 = 24 * 365;
const RETRY_DELAY_MS: i64 = 30 * 60 * 1000;
const BACKUP_FOLDER: &str = "9router-backups";
const GITHUB_API: &str = "https://api.github.com";

static SEND_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Clone)]
struct BackupConfig {
    enabled: bool,
    channel: String,
    interval_hours: u64,
    tg_chat_id: String,
    tg_bot_token: String,
    gh_repo: String,
    gh_token: String,
}

pub async fn view(config: Option<&Value>) -> laravel::Result<Value> {
    let config = parse_config(config);
    let status = read_status().await?;
    let next_run_at = next_run_at(&config, &status, chrono::Utc::now().timestamp_millis());

    Ok(json!({
        "config": {
            "enabled": config.enabled,
            "channel": config.channel,
            "intervalHours": config.interval_hours,
            "tgChatId": config.tg_chat_id,
            "ghRepo": config.gh_repo,
            "hasTgToken": !config.tg_bot_token.is_empty(),
            "hasGhToken": !config.gh_token.is_empty(),
        },
        "status": {
            "lastSentAt": status.get("lastSentAt"),
            "lastError": status.get("lastError"),
            "lastStatus": status.get("lastStatus"),
            "lastChannel": status.get("lastChannel"),
            "lastSizeBytes": status.get("lastSizeBytes"),
        },
        "nextRunAt": next_run_at,
    }))
}

pub async fn send_now() -> Result<Value, String> {
    let lock = SEND_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock
        .try_lock()
        .map_err(|_| "A backup is already being sent".to_string())?;

    let current = settings::read().await.map_err(|error| error.to_string())?;
    let config = parse_config(current.get("autoBackup"));
    if config.channel == "github" {
        if config.gh_token.is_empty() || config.gh_repo.is_empty() {
            return Err("GitHub backup not configured (token / owner/repo)".into());
        }
    } else if config.tg_bot_token.is_empty() || config.tg_chat_id.is_empty() {
        return Err("Telegram backup not configured (bot token / chat id)".into());
    }

    let now = now_iso();
    let result = async {
        let mut payload = export_backup_value().await.map_err(|error| error.to_string())?;
        if let Some(settings_obj) = payload.get_mut("settings").and_then(Value::as_object_mut) {
            settings_obj.remove("jwtSecret");
            if let Some(ab) = settings_obj.get_mut("autoBackup").and_then(Value::as_object_mut) {
                ab.remove("tgBotToken");
                ab.remove("ghToken");
            }
        }
        let mut bytes = serde_json::to_vec_pretty(&payload).map_err(|error| error.to_string())?;
        let size_bytes = bytes.len();
        if bytes.len() > MAX_BACKUP_BYTES {
            let error = format!(
                "Backup too large ({:.1} MB > {:.1} MB). Use Download Backup instead",
                bytes.len() as f64 / 1_048_576.0,
                MAX_BACKUP_BYTES as f64 / 1_048_576.0
            );
            bytes.fill(0);
            return Err(error);
        }

        let stamp = chrono::Utc::now().format("%Y-%m-%dT%H-%M-%S-%3fZ").to_string();
        let delivery = if config.channel == "github" {
            send_via_github(&config.gh_token, &config.gh_repo, &bytes, &stamp).await
        } else {
            send_via_telegram(&config.tg_bot_token, &config.tg_chat_id, &bytes, &stamp).await
        };
        bytes.fill(0);
        delivery?;
        Ok::<usize, String>(size_bytes)
    }
    .await;

    match result {
        Ok(size_bytes) => {
            update_status(json!({
                "lastSentAt": now,
                "lastAttemptAt": now,
                "lastStatus": "ok",
                "lastError": null,
                "lastChannel": config.channel,
                "lastSizeBytes": size_bytes,
            }))
            .await
            .map_err(|error| error.to_string())?;
            Ok(json!({ "ok": true, "sizeBytes": size_bytes, "channel": config.channel }))
        }
        Err(error) => {
            update_status(json!({
                "lastAttemptAt": now,
                "lastStatus": "error",
                "lastError": error,
                "lastChannel": config.channel,
            }))
            .await
            .map_err(|status_error| format!("{error}; could not save backup status: {status_error}"))?;
            Err(error)
        }
    }
}

pub async fn tick() -> laravel::Result<()> {
    let current = settings::read().await?;
    let config = parse_config(current.get("autoBackup"));
    if !config.enabled || !has_sender(&config) {
        return Ok(());
    }

    let status = read_status().await?;
    let now = chrono::Utc::now().timestamp_millis();
    if next_run_at(&config, &status, now).is_some_and(|due| due > now) {
        return Ok(());
    }

    if let Err(error) = send_now().await {
        return Err(std::io::Error::other(error).into());
    }
    Ok(())
}

async fn send_via_telegram(token: &str, chat_id: &str, bytes: &[u8], stamp: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|_| "Could not initialize Telegram backup client".to_string())?;
    let size_mb = bytes.len() as f64 / 1_048_576.0;
    let document = multipart::Part::bytes(bytes.to_vec())
        .file_name(format!("9router-backup-{stamp}.json"))
        .mime_str("application/json")
        .map_err(|_| "Could not prepare Telegram backup document".to_string())?;
    let form = multipart::Form::new()
        .text("chat_id", chat_id.to_string())
        .text(
            "caption",
            format!("9Router auto backup v{}. {size_mb:.1} MB", env!("CARGO_PKG_VERSION")),
        )
        .part("document", document);
    let response = client
        .post(format!("https://api.telegram.org/bot{token}/sendDocument"))
        .multipart(form)
        .send()
        .await
        .map_err(|_| "Telegram backup request failed".to_string())?;
    let status = response.status();
    let data = response
        .json::<Value>()
        .await
        .map_err(|_| "Telegram returned an invalid response".to_string())?;
    if !status.is_success() || data.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(data
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Telegram API {status}")));
    }
    Ok(())
}

async fn send_via_github(token: &str, repo: &str, bytes: &[u8], stamp: &str) -> Result<(), String> {
    let (owner, name) = repo
        .split_once('/')
        .filter(|(owner, name)| valid_repo_part(owner) && valid_repo_part(name))
        .ok_or_else(|| "GitHub repo must be in owner/repo format".to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent("9Router")
        .build()
        .map_err(|_| "Could not initialize GitHub backup client".to_string())?;
    let repo_path = format!("repos/{owner}/{name}");
    let repo_info = github_request(&client, token, &repo_path, Method::GET, None).await?;
    let branch = repo_info
        .get("default_branch")
        .and_then(Value::as_str)
        .filter(|branch| !branch.is_empty())
        .unwrap_or("main");
    let encoded_branch = encode_path_segment(branch);
    let (status, branch_ref) = github_request_with_status(
        &client,
        token,
        &format!("{repo_path}/git/ref/heads/{encoded_branch}"),
        Method::GET,
        None,
    )
    .await?;
    let base_sha = if status == StatusCode::NOT_FOUND {
        None
    } else if status.is_success() {
        Some(
            branch_ref
                .get("object")
                .and_then(|object| object.get("sha"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "GitHub did not return the repository branch id".to_string())?,
        )
    } else {
        return Err(github_error(status, &branch_ref));
    };

    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let blob = github_request(
        &client,
        token,
        &format!("{repo_path}/git/blobs"),
        Method::POST,
        Some(json!({ "content": encoded, "encoding": "base64" })),
    )
    .await?;
    let blob_sha = blob
        .get("sha")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub did not return the backup blob id".to_string())?;
    let tree = vec![
        json!({
            "path": format!("{BACKUP_FOLDER}/9router-backup-{stamp}.json"),
            "mode": "100644",
            "type": "blob",
            "sha": blob_sha
        }),
        json!({
            "path": format!("{BACKUP_FOLDER}/latest.json"),
            "mode": "100644",
            "type": "blob",
            "sha": blob_sha
        }),
    ];
    let mut tree_input = json!({ "tree": tree });
    if let Some(base_sha) = &base_sha {
        tree_input["base_tree"] = json!(base_sha);
    }
    let new_tree = github_request(
        &client,
        token,
        &format!("{repo_path}/git/trees"),
        Method::POST,
        Some(tree_input),
    )
    .await?;
    let tree_sha = new_tree
        .get("sha")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub did not return the backup tree id".to_string())?;
    let mut commit_input = json!({
        "message": format!(
            "chore(backup): 9router auto backup {stamp} ({:.1} MB)",
            bytes.len() as f64 / 1_048_576.0
        ),
        "tree": tree_sha,
        "parents": []
    });
    if let Some(base_sha) = &base_sha {
        commit_input["parents"] = json!([base_sha]);
    }
    let commit = github_request(
        &client,
        token,
        &format!("{repo_path}/git/commits"),
        Method::POST,
        Some(commit_input),
    )
    .await?;
    let commit_sha = commit
        .get("sha")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub did not return the backup commit id".to_string())?;
    if base_sha.is_some() {
        github_request(
            &client,
            token,
            &format!("{repo_path}/git/refs/heads/{encoded_branch}"),
            Method::PATCH,
            Some(json!({ "sha": commit_sha, "force": false })),
        )
        .await?;
    } else {
        github_request(
            &client,
            token,
            &format!("{repo_path}/git/refs"),
            Method::POST,
            Some(json!({ "ref": format!("refs/heads/{branch}"), "sha": commit_sha })),
        )
        .await?;
    }
    Ok(())
}

async fn github_request(
    client: &reqwest::Client,
    token: &str,
    path: &str,
    method: Method,
    body: Option<Value>,
) -> Result<Value, String> {
    let (status, data) = github_request_with_status(client, token, path, method, body).await?;
    if !status.is_success() {
        return Err(github_error(status, &data));
    }
    Ok(data)
}

async fn github_request_with_status(
    client: &reqwest::Client,
    token: &str,
    path: &str,
    method: Method,
    body: Option<Value>,
) -> Result<(StatusCode, Value), String> {
    let mut request = client
        .request(method, format!("{GITHUB_API}/{path}"))
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send()
        .await
        .map_err(|_| "GitHub backup request failed".to_string())?;
    let status = response.status();
    let data = match response.json::<Value>().await {
        Ok(data) => data,
        Err(_) if !status.is_success() => json!({}),
        Err(_) => return Err("GitHub returned an invalid response".into()),
    };
    Ok((status, data))
}

fn github_error(status: StatusCode, data: &Value) -> String {
    data.get("message")
        .and_then(Value::as_str)
        .map(|message| format!("GitHub API {status}: {message}"))
        .unwrap_or_else(|| format!("GitHub API {status}"))
}

fn parse_config(config: Option<&Value>) -> BackupConfig {
    let config = config.cloned().unwrap_or_else(|| json!({}));
    let interval_hours = config
        .get("intervalHours")
        .and_then(Value::as_u64)
        .unwrap_or(24)
        .clamp(MIN_INTERVAL_HOURS, MAX_INTERVAL_HOURS);
    BackupConfig {
        enabled: config.get("enabled").and_then(Value::as_bool) == Some(true),
        channel: if config.get("channel").and_then(Value::as_str) == Some("github") {
            "github".into()
        } else {
            "telegram".into()
        },
        interval_hours,
        tg_chat_id: config.get("tgChatId").and_then(Value::as_str).unwrap_or("").to_string(),
        tg_bot_token: config
            .get("tgBotToken")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        gh_repo: config.get("ghRepo").and_then(Value::as_str).unwrap_or("").to_string(),
        gh_token: config.get("ghToken").and_then(Value::as_str).unwrap_or("").to_string(),
    }
}

async fn read_status() -> laravel::Result<Value> {
    Ok(kv::get(STATUS_SCOPE, STATUS_KEY).await?.unwrap_or_else(|| json!({})))
}

async fn update_status(patch: Value) -> laravel::Result<()> {
    let mut status = read_status().await?;
    if !status.is_object() {
        status = json!({});
    }
    if let (Some(status), Some(patch)) = (status.as_object_mut(), patch.as_object()) {
        for (key, value) in patch {
            status.insert(key.clone(), value.clone());
        }
    }
    kv::put(STATUS_SCOPE, STATUS_KEY, &status).await
}

fn next_run_at(config: &BackupConfig, status: &Value, now: i64) -> Option<i64> {
    if !config.enabled || !has_sender(config) {
        return None;
    }
    if status.get("lastStatus").and_then(Value::as_str) == Some("error")
        && let Some(last_attempt) = status.get("lastAttemptAt").and_then(Value::as_str)
        && let Ok(last_attempt) = chrono::DateTime::parse_from_rfc3339(last_attempt)
    {
        return Some(last_attempt.timestamp_millis() + RETRY_DELAY_MS);
    }
    if let Some(last_sent) = status.get("lastSentAt").and_then(Value::as_str)
        && let Ok(last_sent) = chrono::DateTime::parse_from_rfc3339(last_sent)
    {
        return Some(
            last_sent.timestamp_millis() + i64::try_from(config.interval_hours).unwrap_or(i64::MAX) * 60 * 60 * 1000,
        );
    }
    Some(now)
}

fn has_sender(config: &BackupConfig) -> bool {
    if config.channel == "github" {
        !config.gh_token.is_empty() && !config.gh_repo.is_empty()
    } else {
        !config.tg_bot_token.is_empty() && !config.tg_chat_id.is_empty()
    }
}

fn valid_repo_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}
