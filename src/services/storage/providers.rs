use laravel::db;
use serde_json::{Value, json};

use super::{new_id, now_iso};

fn row_to_json(row: &laravel::db::Row) -> laravel::Result<Value> {
    let id: String = row.try_get("id")?;
    let provider: String = row.try_get("provider")?;
    let auth_type: String = row.try_get("authType")?;
    let name: Option<String> = row.try_get::<Option<String>>("name")?;
    let email: Option<String> = row.try_get::<Option<String>>("email")?;
    let priority: Option<i64> = row.try_get::<Option<i64>>("priority")?;
    let is_active: i64 = row.try_get::<Option<i64>>("isActive")?.unwrap_or(1);
    let data: String = row.try_get("data")?;
    let created_at: Option<String> = row.try_get::<Option<String>>("createdAt")?;
    let updated_at: Option<String> = row.try_get::<Option<String>>("updatedAt")?;
    let mut object = serde_json::from_str::<Value>(&data).unwrap_or_else(|_| json!({}));
    if let Some(map) = object.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.insert("provider".into(), json!(provider));
        map.insert("authType".into(), json!(auth_type));
        map.insert("name".into(), json!(name));
        map.insert("email".into(), json!(email));
        map.insert("priority".into(), json!(priority));
        map.insert("isActive".into(), json!(is_active != 0));
        map.insert("createdAt".into(), json!(created_at));
        map.insert("updatedAt".into(), json!(updated_at));
    }
    Ok(object)
}

pub async fn list() -> laravel::Result<Vec<Value>> {
    let rows = db::query!("SELECT id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt FROM providerConnections ORDER BY priority ASC, createdAt ASC")
        .select()
        .await?;
    rows.iter().map(row_to_json).collect()
}

pub async fn list_by_provider(provider: &str) -> laravel::Result<Vec<Value>> {
    let rows = db::query!("SELECT id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt FROM providerConnections WHERE provider = {provider} AND isActive = 1 ORDER BY priority ASC, createdAt ASC")
        .select()
        .await?;
    rows.iter().map(row_to_json).collect()
}

pub async fn get(id: &str) -> laravel::Result<Option<Value>> {
    let row = db::query!("SELECT id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt FROM providerConnections WHERE id = {id}")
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
    let provider = input.get("provider").and_then(Value::as_str).unwrap_or("");
    let auth_type = input.get("authType").and_then(Value::as_str).unwrap_or("apikey");
    let name = input.get("name").and_then(Value::as_str);
    let email = input.get("email").and_then(Value::as_str);
    let priority = input.get("priority").and_then(Value::as_i64);
    let is_active = if input.get("isActive").and_then(Value::as_bool) == Some(false) {
        0
    } else {
        1
    };
    let mut data = input.clone();
    if let Some(map) = data.as_object_mut() {
        for key in [
            "id",
            "provider",
            "authType",
            "name",
            "email",
            "priority",
            "isActive",
            "createdAt",
            "updatedAt",
        ] {
            map.remove(key);
        }
    }
    let data_raw = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_string());
    let now = now_iso();

    db::query!(
        "INSERT INTO providerConnections (id, provider, authType, name, email, priority, isActive, data, createdAt, updatedAt) VALUES ({id}, {provider}, {auth_type}, {name}, {email}, {priority}, {is_active}, {data_raw}, {now}, {now})"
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
            if key.starts_with("modelLock_") && value.is_null() {
                target.remove(key);
            } else {
                target.insert(key.clone(), value.clone());
            }
        }
    }
    let provider = merged.get("provider").and_then(Value::as_str).unwrap_or("");
    let auth_type = merged.get("authType").and_then(Value::as_str).unwrap_or("apikey");
    let name = merged.get("name").and_then(Value::as_str);
    let email = merged.get("email").and_then(Value::as_str);
    let priority = merged.get("priority").and_then(Value::as_i64);
    let is_active = if merged.get("isActive").and_then(Value::as_bool) == Some(false) {
        0
    } else {
        1
    };
    let mut data = merged.clone();
    if let Some(map) = data.as_object_mut() {
        for key in [
            "id",
            "provider",
            "authType",
            "name",
            "email",
            "priority",
            "isActive",
            "createdAt",
            "updatedAt",
        ] {
            map.remove(key);
        }
    }
    let data_raw = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_string());
    let now = now_iso();

    db::query!(
        "UPDATE providerConnections SET provider = {provider}, authType = {auth_type}, name = {name}, email = {email}, priority = {priority}, isActive = {is_active}, data = {data_raw}, updatedAt = {now} WHERE id = {id}"
    )
    .update()
    .await?;
    get(id).await
}

pub async fn delete(id: &str) -> laravel::Result<bool> {
    let affected = db::query!("DELETE FROM providerConnections WHERE id = {id}")
        .delete()
        .await?;
    Ok(affected > 0)
}
