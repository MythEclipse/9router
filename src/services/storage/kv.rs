use laravel::db;
use serde_json::Value;

pub async fn get(scope: &str, key: &str) -> laravel::Result<Option<Value>> {
    let row = db::query!("SELECT value FROM kv WHERE scope = {scope} AND key = {key}")
        .select_one()
        .await?;
    Ok(row.and_then(|row| {
        row.try_get::<String>("value")
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
    }))
}

pub async fn put(scope: &str, key: &str, value: &Value) -> laravel::Result<()> {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
    db::query!(
        "INSERT INTO kv (scope, key, value) VALUES ({scope}, {key}, {raw}) ON CONFLICT(scope, key) DO UPDATE SET value = excluded.value"
    )
    .insert()
    .await?;
    Ok(())
}

pub async fn delete(scope: &str, key: &str) -> laravel::Result<()> {
    db::query!("DELETE FROM kv WHERE scope = {scope} AND key = {key}")
        .delete()
        .await?;
    Ok(())
}

pub async fn list(scope: &str) -> laravel::Result<Vec<Value>> {
    let rows = db::query!("SELECT key, value FROM kv WHERE scope = {scope} ORDER BY key")
        .select()
        .await?;
    let mut out = Vec::new();
    for row in rows {
        if let Ok(raw) = row.try_get::<String>("value")
            && let Ok(value) = serde_json::from_str::<Value>(&raw)
        {
            out.push(value);
        }
    }
    Ok(out)
}
