use laravel::db;
use serde_json::Value;

use super::{kv, new_id, now_iso};

const DEFAULT_SETTINGS: &str = "{}";

/// Read the single settings row as a JSON object. Returns `{}` when unset.
pub async fn read() -> laravel::Result<Value> {
    let row = db::query!("SELECT data FROM settings WHERE id = 1")
        .select_one()
        .await?;
    match row {
        Some(row) => {
            let raw: String = row.try_get("data")?;
            Ok(serde_json::from_str(&raw).unwrap_or_else(|_| Value::Object(Default::default())))
        }
        None => Ok(serde_json::from_str(DEFAULT_SETTINGS).unwrap_or(Value::Null)),
    }
}

/// Merge `patch` into the stored settings object (shallow merge, matching the legacy
/// `PATCH /api/settings` contract).
pub async fn merge(patch: &Value) -> laravel::Result<Value> {
    let mut current = read().await?;
    if !current.is_object() {
        current = Value::Object(Default::default());
    }
    let previous = current.clone();
    merge_into(&mut current, patch);
    let _ = record_history(&previous).await;
    write(&current).await?;
    Ok(current)
}

fn merge_into(current: &mut Value, patch: &Value) {
    if let (Some(object), Some(patch_object)) = (current.as_object_mut(), patch.as_object()) {
        for (key, value) in patch_object {
            object.insert(key.clone(), value.clone());
        }
    }
}

pub async fn write(settings: &Value) -> laravel::Result<()> {
    let data = serde_json::to_string(settings).unwrap_or_else(|_| "{}".to_string());
    db::query!("INSERT INTO settings (id, data) VALUES (1, {data}) ON CONFLICT(id) DO UPDATE SET data = excluded.data")
        .insert()
        .await?;
    Ok(())
}

/// The dashboard password hash stored in settings, if any.
pub async fn password_hash() -> laravel::Result<Option<String>> {
    let settings = read().await?;
    Ok(settings
        .get("password")
        .and_then(|value| value.as_str())
        .map(str::to_string))
}

pub async fn touch_updated_at() -> String {
    now_iso()
}

async fn record_history(snapshot: &Value) -> laravel::Result<()> {
    let entry = serde_json::json!({
        "id": new_id(),
        "at": now_iso(),
        "settings": snapshot,
    });
    let id = entry.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
    kv::put("settings_history", &id, &entry).await?;
    Ok(())
}

/// Settings change history, newest last.
pub async fn history() -> laravel::Result<Vec<Value>> {
    let mut entries = kv::list("settings_history").await?;
    entries.sort_by(|a, b| {
        a.get("at")
            .and_then(Value::as_str)
            .cmp(&b.get("at").and_then(Value::as_str))
    });
    if entries.len() > 50 {
        let excess = entries.len() - 50;
        for entry in entries.drain(..excess) {
            if let Some(id) = entry.get("id").and_then(Value::as_str) {
                let _ = kv::delete("settings_history", id).await;
            }
        }
    }
    Ok(entries)
}

/// Restore a settings snapshot by history id.
pub async fn rollback(id: &str) -> laravel::Result<Option<Value>> {
    let Some(entry) = kv::get("settings_history", id).await? else {
        return Ok(None);
    };
    let snapshot = entry.get("settings").cloned().unwrap_or_else(|| serde_json::json!({}));
    write(&snapshot).await?;
    Ok(Some(snapshot))
}
