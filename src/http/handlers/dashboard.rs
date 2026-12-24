use laravel::inertia::{self, Page, props};

use crate::services::gateway::providers;
use crate::services::storage::{api_keys, combos, providers as provider_store, usage};

pub async fn login() -> Page {
    inertia::render("Login", props! { appName => "9router" })
}

pub async fn dashboard() -> laravel::Result<Page> {
    let totals = usage::totals().await?;
    let history = usage::recent(10).await?;
    let keys = api_keys::list().await?.len();
    let combos_list = combos::list().await?;
    let connections = provider_store::list().await?;
    Ok(inertia::render(
        "Dashboard",
        props! {
            totals,
            history,
            keyCount => keys,
            comboCount => combos_list.len(),
            providerCount => providers::all().len(),
            connectionCount => connections.len(),
        },
    ))
}

pub async fn providers_page() -> laravel::Result<Page> {
    let connections: Vec<_> = provider_store::list()
        .await?
        .into_iter()
        .map(|mut connection| {
            if let Some(map) = connection.as_object_mut() {
                for key in ["apiKey", "accessToken", "refreshToken", "idToken", "password"] {
                    map.remove(key);
                }
            }
            connection
        })
        .collect();
    let catalog: Vec<_> = providers::all()
        .iter()
        .map(|entry| {
            serde_json::json!({
                "id": providers::id_of(entry),
                "alias": providers::alias_of(entry),
                "name": entry.get("name").and_then(|v| v.as_str()).unwrap_or(providers::alias_of(entry)),
                "modelCount": providers::models(entry).len(),
            })
        })
        .collect();
    Ok(inertia::render("Providers", props! { connections, catalog }))
}

pub async fn combos_page() -> laravel::Result<Page> {
    let combos_list = combos::list().await?;
    Ok(inertia::render("Combos", props! { combos => combos_list }))
}

pub async fn keys_page() -> laravel::Result<Page> {
    let keys = api_keys::list().await?;
    Ok(inertia::render("Keys", props! { keys }))
}

pub async fn usage_page() -> laravel::Result<Page> {
    let totals = usage::totals().await?;
    let history = usage::recent(100).await?;
    Ok(inertia::render("Usage", props! { totals, history }))
}

pub async fn settings_page() -> laravel::Result<Page> {
    let mut settings = crate::services::storage::settings::read().await?;
    if let Some(map) = settings.as_object_mut() {
        map.remove("password");
        map.remove("jwtSecret");
    }
    Ok(inertia::render("Settings", props! { settings }))
}
