use laravel::db;
use serde_json::{Value, json};

use super::{new_id, now_iso};

fn row_to_json(row: &laravel::db::Row) -> laravel::Result<Value> {
    let id: String = row.try_get("id")?;
    let kind: Option<String> = row.try_get::<Option<String>>("type")?;
    let name: Option<String> = row.try_get::<Option<String>>("name")?;
    let data: String = row.try_get("data")?;
    let created_at: Option<String> = row.try_get::<Option<String>>("createdAt")?;
    let updated_at: Option<String> = row.try_get::<Option<String>>("updatedAt")?;
    let mut object = serde_json::from_str::<Value>(&data).unwrap_or_else(|_| json!({}));
    if let Some(map) = object.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.insert("type".into(), json!(kind));
        map.insert("name".into(), json!(name));
        map.insert("createdAt".into(), json!(created_at));
        map.insert("updatedAt".into(), json!(updated_at));
    }
    Ok(object)
}

pub async fn list() -> laravel::Result<Vec<Value>> {
    let rows =
        db::query!("SELECT id, type, name, data, createdAt, updatedAt FROM providerNodes ORDER BY createdAt ASC")
            .select()
            .await?;
    rows.iter().map(row_to_json).collect()
}

pub async fn get(id: &str) -> laravel::Result<Option<Value>> {
    let row = db::query!("SELECT id, type, name, data, createdAt, updatedAt FROM providerNodes WHERE id = {id}")
        .select_one()
        .await?;
    row.as_ref().map(row_to_json).transpose()
}

pub async fn create(input: &Value) -> laravel::Result<Value> {
    let kind = input.get("type").and_then(Value::as_str);
    let id = input
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| match kind {
            Some(k @ ("custom-embedding" | "openai-compatible" | "anthropic-compatible")) => {
                format!("{k}-{}", new_id())
            }
            _ => new_id(),
        });
    let name = input.get("name").and_then(Value::as_str);
    let mut data = input.clone();
    if let Some(map) = data.as_object_mut() {
        for key in ["id", "type", "name", "createdAt", "updatedAt"] {
            map.remove(key);
        }
    }
    let data_raw = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_string());
    let now = now_iso();
    db::query!(
        "INSERT INTO providerNodes (id, type, name, data, createdAt, updatedAt) VALUES ({id}, {kind}, {name}, {data_raw}, {now}, {now})"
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
    let kind = merged.get("type").and_then(Value::as_str);
    let name = merged.get("name").and_then(Value::as_str);
    let mut data = merged.clone();
    if let Some(map) = data.as_object_mut() {
        for key in ["id", "type", "name", "createdAt", "updatedAt"] {
            map.remove(key);
        }
    }
    let data_raw = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_string());
    let now = now_iso();
    db::query!(
        "UPDATE providerNodes SET type = {kind}, name = {name}, data = {data_raw}, updatedAt = {now} WHERE id = {id}"
    )
    .update()
    .await?;
    get(id).await
}

pub async fn delete(id: &str) -> laravel::Result<bool> {
    let affected = db::query!("DELETE FROM providerNodes WHERE id = {id}").delete().await?;
    Ok(affected > 0)
}
