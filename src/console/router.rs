use laravel::console::{Console, command};
use serde_json::json;

use crate::services::gateway::providers;
use crate::services::storage::{api_keys, combos};

/// Create a 9router API key and print it.
#[command("keys:create")]
pub async fn keys_create(name: String, console: &mut Console) -> laravel::Result<()> {
    let created = api_keys::create(&json!({ "name": name })).await?;
    let key = created.get("key").and_then(|value| value.as_str()).unwrap_or("");
    console.line(format!("Created API key {name}: {key}"));
    Ok(())
}

/// List configured 9router API keys.
#[command("keys:list")]
pub async fn keys_list(console: &mut Console) -> laravel::Result<()> {
    for key in api_keys::list().await? {
        let name = key.get("name").and_then(|v| v.as_str()).unwrap_or("(unnamed)");
        let value = key.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let active = key.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
        console.line(format!("{name}\t{value}\tactive={active}"));
    }
    Ok(())
}

/// List the built-in provider registry.
#[command("providers:list")]
pub async fn providers_list(console: &mut Console) {
    console.line(format!("{} providers registered", providers::all().len()));
    for entry in providers::all() {
        console.line(format!(
            "{}\t{}\t{} models",
            providers::id_of(entry),
            providers::alias_of(entry),
            providers::models(entry).len()
        ));
    }
}

/// List configured combos.
#[command("combos:list")]
pub async fn combos_list(console: &mut Console) -> laravel::Result<()> {
    for combo in combos::list().await? {
        let name = combo.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let models = combo.get("models").map(|v| v.to_string()).unwrap_or_default();
        console.line(format!("{name}\t{models}"));
    }
    Ok(())
}
