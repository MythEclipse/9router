use laravel::inertia::{self, Page, props};
use laravel::prelude::Json;

use crate::services::gateway::providers;
use crate::services::storage::{api_keys, combos, providers as provider_store, usage};

pub async fn legacy_app() -> Page {
    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "storage/app".to_string());
    let path = std::path::Path::new(&data_dir).join("machine-id");
    let machine_id = std::fs::read_to_string(&path)
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "local".to_string());
    inertia::render("LegacyApp", props! { machineId => machine_id })
}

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

macro_rules! data_page {
    ($($name:ident => ($title:expr, $endpoint:expr, $editable:expr, $actions:expr, $loader:expr)),* $(,)?) => {
        $(
            pub async fn $name() -> laravel::Result<Page> {
                let Json(data) = ($loader).await?;
                Ok(inertia::render(
                    "Resource",
                    props! {
                        title => $title,
                        endpoint => $endpoint,
                        editable => $editable,
                        actions => $actions,
                        data,
                    },
                ))
            }
        )*
    };
}

fn action(label: &str, method: &str, url: &str) -> serde_json::Value {
    serde_json::json!({ "label": label, "method": method, "url": url })
}

data_page!(
    endpoints_page => ("Endpoints", "/api/v1", false, Vec::<serde_json::Value>::new(), crate::http::handlers::v1_compat::root()),
    cli_tools_page => ("CLI Tools", "/api/cli-tools", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::cli_tools_index()),
    translator_page => ("Translator", "/api/translator/status", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::translator_status()),
    media_providers_page => ("Media Providers", "/api/media-providers", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::media_providers()),
    plugins_page => ("Plugins", "/api/plugins", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::plugins_show()),
    mcp_page => ("MCP", "/api/mcp", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::mcp_show()),
    memory_page => ("Memory", "/api/memory", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::memory_index()),
    notifications_page => ("Notifications", "/api/notifications", false, vec![action("Scan alerts", "POST", "/api/notifications/scan")], crate::http::handlers::admin::notifications_index()),
    cloud_page => ("Cloud", "/api/cloud/status", false, vec![action("Sync now", "POST", "/api/cloud/sync")], crate::http::handlers::extras::cloud_status()),
    tunnel_page => ("Tunnel", "/api/tunnel/status", false, vec![action("Start tunnel", "POST", "/api/tunnel/start"), action("Stop tunnel", "POST", "/api/tunnel/stop")], crate::http::handlers::extras::tunnel_status()),
    headroom_page => ("Headroom", "/api/headroom", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::headroom_show()),
    pxpipe_page => ("Pxpipe", "/api/pxpipe", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::pxpipe_show()),
    models_page => ("Models", "/api/models/info", false, Vec::<serde_json::Value>::new(), crate::http::handlers::v1_compat::models_info()),
    pricing_page => ("Pricing", "/api/pricing", false, Vec::<serde_json::Value>::new(), crate::http::handlers::models::pricing()),
    proxy_pools_page => ("Proxy Pools", "/api/proxy-pools", false, Vec::<serde_json::Value>::new(), crate::http::handlers::proxy_pools::index()),
    provider_nodes_page => ("Provider Nodes", "/api/provider-nodes", false, Vec::<serde_json::Value>::new(), crate::http::handlers::provider_nodes::index()),
    dashboard_jobs_page => ("Dashboard Jobs", "/api/dashboard-jobs", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::dashboard_jobs_index()),
    queue_page => ("Queue", "/api/queue", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::queue_status()),
    backup_page => ("Backup", "/api/backup", false, Vec::<serde_json::Value>::new(), crate::http::handlers::observability::export_backup()),
    skills_page => ("Skills", "/api/config/skills", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::config_show_for("skills")),
    settings_history_page => ("Settings History", "/api/settings/history", false, Vec::<serde_json::Value>::new(), crate::http::handlers::admin::settings_history()),
    tags_page => ("Tags", "/api/tags", false, Vec::<serde_json::Value>::new(), crate::http::handlers::observability::tags()),
);
