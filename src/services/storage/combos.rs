use laravel::db;
use serde_json::{Value, json};

use super::{new_id, now_iso};

fn row_to_json(row: &laravel::db::Row) -> laravel::Result<Value> {
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("name")?;
    let kind: Option<String> = row.try_get::<Option<String>>("kind")?;
    let models_raw: String = row.try_get("models")?;
    let context_window: i64 = row.try_get::<Option<i64>>("contextWindow")?.unwrap_or(0);
    let created_at: Option<String> = row.try_get::<Option<String>>("createdAt")?;
    let updated_at: Option<String> = row.try_get::<Option<String>>("updatedAt")?;
    Ok(json!({
        "id": id,
        "name": name,
        "kind": kind,
        "models": serde_json::from_str::<Value>(&models_raw).unwrap_or_else(|_| json!([])),
        "contextWindow": context_window,
        "createdAt": created_at,
        "updatedAt": updated_at,
    }))
}

pub async fn list() -> laravel::Result<Vec<Value>> {
    let rows =
        db::query!("SELECT id, name, kind, models, contextWindow, createdAt, updatedAt FROM combos ORDER BY name ASC")
            .select()
            .await?;
    rows.iter().map(row_to_json).collect()
}

pub async fn get(id: &str) -> laravel::Result<Option<Value>> {
    let row =
        db::query!("SELECT id, name, kind, models, contextWindow, createdAt, updatedAt FROM combos WHERE id = {id}")
            .select_one()
            .await?;
    row.as_ref().map(row_to_json).transpose()
}

pub async fn find_by_name(name: &str) -> laravel::Result<Option<Value>> {
    let row = db::query!(
        "SELECT id, name, kind, models, contextWindow, createdAt, updatedAt FROM combos WHERE name = {name}"
    )
    .select_one()
    .await?;
    row.as_ref().map(row_to_json).transpose()
}

pub async fn create(input: &Value) -> laravel::Result<Value> {
    let id = input
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(new_id);
    let name = input.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let kind = input.get("kind").and_then(Value::as_str).map(str::to_string);
    let models = input.get("models").cloned().unwrap_or_else(|| json!([]));
    let models_raw = if models.is_string() {
        models.as_str().unwrap_or("[]").to_string()
    } else {
        serde_json::to_string(&models).unwrap_or_else(|_| "[]".to_string())
    };
    let context_window = input.get("contextWindow").and_then(Value::as_i64).unwrap_or(0);
    let now = now_iso();

    db::query!(
        "INSERT INTO combos (id, name, kind, models, contextWindow, createdAt, updatedAt) VALUES ({id}, {name}, {kind}, {models_raw}, {context_window}, {now}, {now})"
    )
    .insert()
    .await?;
    Ok(get(&id).await?.unwrap_or(Value::Null))
}

pub async fn update(id: &str, patch: &Value) -> laravel::Result<Option<Value>> {
    let Some(existing) = get(id).await? else {
        return Ok(None);
    };
    let mut merged = existing.clone();
    if let (Some(target), Some(source)) = (merged.as_object_mut(), patch.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let name = merged.get("name").and_then(Value::as_str).unwrap_or("");
    let kind = merged.get("kind").and_then(Value::as_str);
    let models = merged.get("models").cloned().unwrap_or_else(|| json!([]));
    let models_raw = if models.is_string() {
        models.as_str().unwrap_or("[]").to_string()
    } else {
        serde_json::to_string(&models).unwrap_or_else(|_| "[]".to_string())
    };
    let context_window = merged.get("contextWindow").and_then(Value::as_i64).unwrap_or(0);
    let now = now_iso();

    db::query!(
        "UPDATE combos SET name = {name}, kind = {kind}, models = {models_raw}, contextWindow = {context_window}, updatedAt = {now} WHERE id = {id}"
    )
    .update()
    .await?;
    get(id).await
}

pub async fn delete(id: &str) -> laravel::Result<bool> {
    let affected = db::query!("DELETE FROM combos WHERE id = {id}").delete().await?;
    Ok(affected > 0)
}
