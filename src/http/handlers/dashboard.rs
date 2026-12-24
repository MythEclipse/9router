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

pub async fn oauth_page() -> laravel::Result<Page> {
    let providers: Vec<serde_json::Value> = crate::services::gateway::providers::all()
        .iter()
        .map(|entry| {
            let id = crate::services::gateway::providers::id_of(entry);
            let mut status = crate::http::handlers::admin::oauth_status_for(id);
            if let Some(map) = status.as_object_mut() {
                map.insert(
                    "name".into(),
                    serde_json::json!(entry.get("name").and_then(serde_json::Value::as_str).unwrap_or(id)),
                );
                map.insert(
                    "alias".into(),
                    serde_json::json!(crate::services::gateway::providers::alias_of(entry)),
                );
            }
            status
        })
        .collect();
    Ok(inertia::render("OAuth", props! { providers }))
}

pub async fn tray_page() -> laravel::Result<Page> {
    let status = crate::services::tray::status();
    Ok(inertia::render("Tray", props! { status }))
}

pub async fn diagnostics_page() -> laravel::Result<Page> {
    let latency = crate::http::handlers::usage::latency_payload().await?;
    let comparison = crate::http::handlers::usage::model_comparison_payload().await?;
    let logs = crate::services::storage::observability::list_error_logs(200).await?;
    Ok(inertia::render(
        "Diagnostics",
        props! {
            latency => latency,
            models => comparison["models"].clone(),
            logs => logs,
        },
    ))
}

pub async fn security_page() -> laravel::Result<Page> {
    let events = crate::services::storage::observability::list_security_events(200).await?;
    Ok(inertia::render("Security", props! { events }))
}

pub async fn access_events_page() -> laravel::Result<Page> {
    let events = crate::services::storage::observability::list_access_events(200).await?;
    Ok(inertia::render("AccessEvents", props! { events }))
}

pub async fn mitm_page() -> laravel::Result<Page> {
    let status = crate::services::mitm::status().await?;
    Ok(inertia::render("Mitm", props! { status }))
}

pub async fn analytics_page() -> laravel::Result<Page> {
    let stats = crate::http::handlers::usage::stats_payload().await?;
    Ok(inertia::render(
        "Analytics",
        props! {
            totals => stats["totals"].clone(),
            byProvider => stats["byProvider"].clone(),
            byModel => stats["byModel"].clone(),
        },
    ))
}

pub async fn errors_page() -> laravel::Result<Page> {
    let errors: Vec<_> = usage::recent(1000)
        .await?
        .into_iter()
        .filter(|entry| entry.get("status").and_then(|v| v.as_str()) != Some("success"))
        .collect();
    Ok(inertia::render("Errors", props! { errors }))
}

pub async fn logs_page() -> laravel::Result<Page> {
    let logs = usage::recent(200).await?;
    Ok(inertia::render("Logs", props! { logs }))
}

pub async fn settings_page() -> laravel::Result<Page> {
    let mut settings = crate::services::storage::settings::read().await?;
    if let Some(map) = settings.as_object_mut() {
        map.remove("password");
        map.remove("jwtSecret");
    }
    Ok(inertia::render("Settings", props! { settings }))
}

macro_rules! resource_page {
    ($($name:ident => ($title:expr, $endpoint:expr)),* $(,)?) => {
        $(
            pub async fn $name() -> Page {
                inertia::render(
                    "Resource",
                    props! { title => $title, endpoint => $endpoint },
                )
            }
        )*
    };
}

resource_page!(
    endpoints_page => ("Endpoints", "/api/v1"),
    cli_tools_page => ("CLI Tools", "/api/cli-tools"),
    translator_page => ("Translator", "/api/translator/status"),
    media_providers_page => ("Media Providers", "/api/media-providers"),
    plugins_page => ("Plugins", "/api/plugins"),
    mcp_page => ("MCP", "/api/mcp"),
    memory_page => ("Memory", "/api/memory"),
    notifications_page => ("Notifications", "/api/notifications"),
    cloud_page => ("Cloud", "/api/cloud/status"),
    tunnel_page => ("Tunnel", "/api/tunnel/status"),
    headroom_page => ("Headroom", "/api/headroom"),
    pxpipe_page => ("Pxpipe", "/api/pxpipe"),
    models_page => ("Models", "/api/models/info"),
    pricing_page => ("Pricing", "/api/pricing"),
    proxy_pools_page => ("Proxy Pools", "/api/proxy-pools"),
    provider_nodes_page => ("Provider Nodes", "/api/provider-nodes"),
    dashboard_jobs_page => ("Dashboard Jobs", "/api/dashboard-jobs"),
    queue_page => ("Queue", "/api/queue"),
    backup_page => ("Backup", "/api/backup"),
    skills_page => ("Skills", "/api/config/skills"),
    settings_history_page => ("Settings History", "/api/settings/history"),
    tags_page => ("Tags", "/api/tags"),
);
