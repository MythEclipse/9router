use laravel::db;
use serde_json::{Value, json};

use super::{new_id, now_iso};

pub async fn usage_daily() -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT substr(timestamp, 1, 10) AS day, COUNT(*) AS requests, COALESCE(SUM(promptTokens), 0) AS prompt_tokens, COALESCE(SUM(completionTokens), 0) AS completion_tokens, COALESCE(SUM(cost), 0.0) AS cost FROM usageHistory GROUP BY day ORDER BY day DESC LIMIT 90"
    )
    .select()
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        let day: String = row.try_get("day")?;
        let requests: i64 = row.try_get::<Option<i64>>("requests")?.unwrap_or(0);
        let prompt_tokens: i64 = row.try_get::<Option<i64>>("prompt_tokens")?.unwrap_or(0);
        let completion_tokens: i64 = row.try_get::<Option<i64>>("completion_tokens")?.unwrap_or(0);
        let cost: f64 = row.try_get::<Option<f64>>("cost")?.unwrap_or(0.0);
        out.push(json!({
            "date": day,
            "requests": requests,
            "promptTokens": prompt_tokens,
            "completionTokens": completion_tokens,
            "cost": cost,
        }));
    }
    Ok(out)
}

pub async fn list_request_details(limit: i64) -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT id, timestamp, provider, model, connectionId, status, data FROM requestDetails ORDER BY timestamp DESC LIMIT {limit}"
    )
    .select()
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        let id: String = row.try_get("id")?;
        let timestamp: String = row.try_get("timestamp")?;
        let provider: Option<String> = row.try_get::<Option<String>>("provider")?;
        let model: Option<String> = row.try_get::<Option<String>>("model")?;
        let connection_id: Option<String> = row.try_get::<Option<String>>("connectionId")?;
        let status: Option<String> = row.try_get::<Option<String>>("status")?;
        let data: String = row.try_get("data")?;
        let mut object = serde_json::from_str::<Value>(&data).unwrap_or_else(|_| json!({}));
        if let Some(map) = object.as_object_mut() {
            map.insert("id".into(), json!(id));
            map.insert("timestamp".into(), json!(timestamp));
            map.insert("provider".into(), json!(provider));
            map.insert("model".into(), json!(model));
            map.insert("connectionId".into(), json!(connection_id));
            map.insert("status".into(), json!(status));
        }
        out.push(object);
    }
    Ok(out)
}

pub async fn insert_request_detail(input: &Value) -> laravel::Result<Value> {
    let id = input
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(new_id);
    let timestamp = input
        .get("timestamp")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(now_iso);
    let provider = input.get("provider").and_then(Value::as_str);
    let model = input.get("model").and_then(Value::as_str);
    let connection_id = input.get("connectionId").and_then(Value::as_str);
    let status = input.get("status").and_then(Value::as_str);
    let mut data = input.clone();
    if let Some(map) = data.as_object_mut() {
        for key in ["id", "timestamp", "provider", "model", "connectionId", "status"] {
            map.remove(key);
        }
    }
    let data_raw = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_string());
    db::query!(
        "INSERT INTO requestDetails (id, timestamp, provider, model, connectionId, status, data) VALUES ({id}, {timestamp}, {provider}, {model}, {connection_id}, {status}, {data_raw})"
    )
    .insert()
    .await?;
    Ok(json!({ "id": id }))
}

pub async fn clear_request_details() -> laravel::Result<()> {
    db::query!("DELETE FROM requestDetails").delete().await?;
    Ok(())
}

pub async fn list_security_events(limit: i64) -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT id, at, type, severity, ip, actor, method, path, status, detail, userAgent FROM securityEvents ORDER BY at DESC LIMIT {limit}"
    )
    .select()
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        let at: String = row.try_get("at")?;
        let event_type: String = row.try_get("type")?;
        let severity: String = row.try_get("severity")?;
        let ip: String = row.try_get("ip")?;
        let actor: Option<String> = row.try_get::<Option<String>>("actor")?;
        let method: Option<String> = row.try_get::<Option<String>>("method")?;
        let path: Option<String> = row.try_get::<Option<String>>("path")?;
        let status: i64 = row.try_get::<Option<i64>>("status")?.unwrap_or(0);
        let detail: Option<String> = row.try_get::<Option<String>>("detail")?;
        let user_agent: Option<String> = row.try_get::<Option<String>>("userAgent")?;
        out.push(json!({
            "id": id, "at": at, "type": event_type, "severity": severity, "ip": ip,
            "actor": actor, "method": method, "path": path, "status": status,
            "detail": detail, "userAgent": user_agent,
        }));
    }
    Ok(out)
}

pub async fn insert_security_event(input: &Value) -> laravel::Result<()> {
    let at = input
        .get("at")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(now_iso);
    let event_type = input.get("type").and_then(Value::as_str).unwrap_or("event");
    let severity = input.get("severity").and_then(Value::as_str).unwrap_or("info");
    let ip = input.get("ip").and_then(Value::as_str).unwrap_or("");
    let actor = input.get("actor").and_then(Value::as_str);
    let method = input.get("method").and_then(Value::as_str);
    let path = input.get("path").and_then(Value::as_str);
    let status = input.get("status").and_then(Value::as_i64).unwrap_or(0);
    let detail = input.get("detail").and_then(Value::as_str);
    let user_agent = input.get("userAgent").and_then(Value::as_str);
    db::query!(
        "INSERT INTO securityEvents (at, type, severity, ip, actor, method, path, status, detail, userAgent) VALUES ({at}, {event_type}, {severity}, {ip}, {actor}, {method}, {path}, {status}, {detail}, {user_agent})"
    )
    .insert()
    .await?;
    Ok(())
}

fn audit_action_and_subject(method: &str, path: &str) -> (String, String) {
    let trimmed = path
        .strip_prefix("/api/")
        .or_else(|| path.strip_prefix('/'))
        .unwrap_or(path)
        .trim_matches('/');
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    let default_verb = match method {
        "POST" => "create",
        "PUT" | "PATCH" => "update",
        "DELETE" => "delete",
        other => other,
    };

    let resource = match parts.first().copied().unwrap_or("system") {
        "keys" => "api_key",
        "providers" => "provider",
        "provider-nodes" => "provider_node",
        "proxy-pools" => "proxy_pool",
        "combos" => "combo",
        "models" => "model",
        "settings" => "settings",
        "pricing" => "pricing",
        "usage" => "usage",
        "backup" => "backup",
        "notifications" => "notification",
        "tags" => "tag",
        "auth" => "auth",
        "oauth" => "oauth",
        other => other,
    };

    let verb = match parts.as_slice() {
        ["providers", "test-batch"] => "test_batch",
        ["auth", "oidc", "test"] | ["auth", "saml", "test"] => "sso_test",
        [_, "test"] | [_, _, "test"] => "test",
        [_, "validate"] => "validate",
        ["proxy-pools", _, "rotate"] => "rotate",
        ["keys", _, "reset-usage"] => "reset_usage",
        ["settings", "password"] => "password_change",
        ["settings", "rollback"] => "rollback",
        ["models", "alias"] => "alias_update",
        ["models", "catalog-sync"] => "catalog_sync",
        ["usage", _, "claude-reset"] => "claude_reset",
        ["usage", _, "codex-reset-credits"] => "codex_reset_credits",
        ["auth", "login"] => "login",
        ["auth", "logout"] => "logout",
        _ => default_verb,
    };

    let action = format!("{resource}.{}", verb.to_ascii_lowercase().replace('-', "_"));
    let subject = if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    };
    (action, subject)
}

fn is_audit_noise(path: &str) -> bool {
    let trimmed = path.trim_end_matches('/');
    trimmed.ends_with("/poll")
        || trimmed.ends_with("/health")
        || trimmed.ends_with("/ping")
        || trimmed.ends_with("/status")
        || trimmed.ends_with("/check")
        || trimmed.ends_with("/stream")
        || trimmed.ends_with("/test")
        || trimmed.ends_with("/test-batch")
        || trimmed.ends_with("/validate")
        || trimmed.ends_with("/refresh")
}

/// List recent non-read dashboard mutations from `accessEvents`, newest first.
/// Excludes polling/health/probe endpoints and matches `action_filter` by exact action or resource prefix.
pub async fn list_audit_events(limit: i64, action_filter: Option<&str>) -> laravel::Result<Vec<Value>> {
    let fetch_limit = (limit * 10).clamp(limit, 5000);
    let rows = db::query!(
        "SELECT id, at, method, path, status, ms, ip, role FROM accessEvents WHERE UPPER(COALESCE(method, '')) NOT IN ('GET', 'HEAD', 'OPTIONS', '') ORDER BY id DESC LIMIT {fetch_limit}"
    )
    .select()
    .await?;
    let filter_norm = action_filter
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");
    let mut out = Vec::with_capacity(rows.len().min(limit as usize));
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        let at: String = row.try_get("at")?;
        let method = row
            .try_get::<Option<String>>("method")?
            .unwrap_or_default()
            .to_uppercase();
        let path = row.try_get::<Option<String>>("path")?.unwrap_or_default();
        if is_audit_noise(&path) {
            continue;
        }
        let status: i64 = row.try_get::<Option<i64>>("status")?.unwrap_or(0);
        let ms: i64 = row.try_get::<Option<i64>>("ms")?.unwrap_or(0);
        let ip = row
            .try_get::<Option<String>>("ip")?
            .unwrap_or_else(|| "unknown".into());
        let role = row
            .try_get::<Option<String>>("role")?
            .unwrap_or_else(|| "admin".into());
        let (action, subject) = audit_action_and_subject(&method, &path);
        if let Some(ref f) = filter_norm
            && action != *f
            && !action.starts_with(&format!("{f}."))
        {
            continue;
        }
        out.push(json!({
            "id": id,
            "at": at,
            "action": action,
            "subject": subject,
            "method": method,
            "path": path,
            "status": status,
            "ms": ms,
            "ip": ip,
            "role": role,
            "detail": {
                "method": method,
                "path": path,
                "status": status,
                "duration": format!("{ms}ms"),
                "ip": ip,
                "role": role,
            },
        }));
        if out.len() >= limit as usize {
            break;
        }
    }
    Ok(out)
}

pub async fn list_access_events(limit: i64) -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT id, at, method, path, status, ms, ip, role FROM accessEvents ORDER BY at DESC LIMIT {limit}"
    )
    .select()
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        let at: String = row.try_get("at")?;
        let method: Option<String> = row.try_get::<Option<String>>("method")?;
        let path: Option<String> = row.try_get::<Option<String>>("path")?;
        let status: i64 = row.try_get::<Option<i64>>("status")?.unwrap_or(0);
        let ms: i64 = row.try_get::<Option<i64>>("ms")?.unwrap_or(0);
        let ip: Option<String> = row.try_get::<Option<String>>("ip")?;
        let role: Option<String> = row.try_get::<Option<String>>("role")?;
        out.push(json!({
            "id": id, "at": at, "method": method, "path": path,
            "status": status, "ms": ms, "ip": ip, "role": role,
        }));
    }
    Ok(out)
}

pub async fn list_error_logs(limit: i64) -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT id, timestamp, provider, model, endpoint, statusCode, errorMessage, errorType, stack, payload FROM errorLogs ORDER BY timestamp DESC LIMIT {limit}"
    )
    .select()
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        let timestamp: String = row.try_get("timestamp")?;
        let provider: Option<String> = row.try_get::<Option<String>>("provider")?;
        let model: Option<String> = row.try_get::<Option<String>>("model")?;
        let endpoint: Option<String> = row.try_get::<Option<String>>("endpoint")?;
        let status_code: Option<i64> = row.try_get::<Option<i64>>("statusCode")?;
        let error_message: String = row.try_get("errorMessage")?;
        let error_type: Option<String> = row.try_get::<Option<String>>("errorType")?;
        let stack: Option<String> = row.try_get::<Option<String>>("stack")?;
        let payload: Option<String> = row.try_get::<Option<String>>("payload")?;
        out.push(json!({
            "id": id, "timestamp": timestamp, "provider": provider, "model": model,
            "endpoint": endpoint, "statusCode": status_code, "errorMessage": error_message,
            "errorType": error_type, "stack": stack, "payload": payload,
        }));
    }
    Ok(out)
}

pub async fn get_error_log(id: i64) -> laravel::Result<Option<Value>> {
    let row = db::query!(
        "SELECT id, timestamp, provider, model, endpoint, statusCode, errorMessage, errorType, stack, payload FROM errorLogs WHERE id = {id}"
    )
    .select_one()
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(json!({
        "id": row.try_get::<i64>("id")?,
        "timestamp": row.try_get::<String>("timestamp")?,
        "provider": row.try_get::<Option<String>>("provider")?,
        "model": row.try_get::<Option<String>>("model")?,
        "endpoint": row.try_get::<Option<String>>("endpoint")?,
        "statusCode": row.try_get::<Option<i64>>("statusCode")?,
        "errorMessage": row.try_get::<String>("errorMessage")?,
        "errorType": row.try_get::<Option<String>>("errorType")?,
        "stack": row.try_get::<Option<String>>("stack")?,
        "payload": row.try_get::<Option<String>>("payload")?,
    })))
}

pub async fn clear_error_logs() -> laravel::Result<u64> {
    let deleted = db::query!("DELETE FROM errorLogs").delete().await?;
    Ok(deleted)
}

pub async fn insert_error_log(input: &Value) -> laravel::Result<()> {
    let timestamp = input
        .get("timestamp")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(now_iso);
    let provider = input.get("provider").and_then(Value::as_str);
    let model = input.get("model").and_then(Value::as_str);
    let endpoint = input.get("endpoint").and_then(Value::as_str);
    let status_code = input.get("statusCode").and_then(Value::as_i64);
    let error_message = input.get("errorMessage").and_then(Value::as_str).unwrap_or("");
    let error_type = input.get("errorType").and_then(Value::as_str);
    let stack = input.get("stack").and_then(Value::as_str);
    let payload = input.get("payload").map(|value| value.to_string());
    db::query!(
        "INSERT INTO errorLogs (timestamp, provider, model, endpoint, statusCode, errorMessage, errorType, stack, payload) VALUES ({timestamp}, {provider}, {model}, {endpoint}, {status_code}, {error_message}, {error_type}, {stack}, {payload})"
    )
    .insert()
    .await?;
    Ok(())
}

/// Record a dashboard access event.
pub async fn insert_access_event(input: &Value) -> laravel::Result<()> {
    let at = input
        .get("at")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(now_iso);
    let method = input.get("method").and_then(Value::as_str).unwrap_or("");
    let path = input.get("path").and_then(Value::as_str).unwrap_or("");
    let status = input.get("status").and_then(Value::as_i64).unwrap_or(0);
    let ms = input.get("ms").and_then(Value::as_i64).unwrap_or(0);
    let ip = input.get("ip").and_then(Value::as_str).unwrap_or("");
    let role = input.get("role").and_then(Value::as_str).unwrap_or("");
    db::query!(
        "INSERT INTO accessEvents (at, method, path, status, ms, ip, role) VALUES ({at}, {method}, {path}, {status}, {ms}, {ip}, {role})"
    )
    .insert()
    .await?;
    Ok(())
}
