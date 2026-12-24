use laravel::db;
use serde_json::Value;

use super::now_iso;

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
    let Some(object) = current.as_object_mut() else {
        current = Value::Object(Default::default());
        let _ = current.as_object_mut();
        merge_into(&mut current, patch);
        write(&current).await?;
        return Ok(current);
    };
    for (key, value) in patch.as_object().into_iter().flatten() {
        object.insert(key.clone(), value.clone());
    }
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
    db::query!(
        "INSERT INTO settings (id, data) VALUES (1, {data}) ON CONFLICT(id) DO UPDATE SET data = excluded.data"
    )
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
