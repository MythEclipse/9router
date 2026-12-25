use laravel::inertia::{self, Page, props};
use laravel::prelude::{Json, Params};

fn read_machine_id() -> String {
    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "storage/app".to_string());
    let path = std::path::Path::new(&data_dir).join("machine-id");
    std::fs::read_to_string(&path)
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "local".to_string())
}

pub async fn endpoint_page() -> Page {
    inertia::render("Dashboard/Endpoint", props! { machineId => read_machine_id() })
}

pub async fn provider_detail_page(Params(id): Params<String>) -> Page {
    inertia::render(
        "Dashboard/ProviderDetail",
        props! {
            id => id.clone(),
            params => serde_json::json!({ "id": id }),
        },
    )
}

pub async fn cli_tools_page() -> Page {
    inertia::render("Dashboard/CliTools", props! { machineId => read_machine_id() })
}

pub async fn cli_tool_detail_page(Params(tool_id): Params<String>) -> Page {
    inertia::render(
        "Dashboard/CliToolDetail",
        props! {
            toolId => tool_id.clone(),
            machineId => read_machine_id(),
            params => serde_json::json!({ "toolId": tool_id }),
        },
    )
}

pub async fn media_combo_page(Params(id): Params<String>) -> Page {
    inertia::render(
        "Dashboard/MediaCombo",
        props! {
            id => id.clone(),
            params => serde_json::json!({ "id": id }),
        },
    )
}

pub async fn media_kind_page(Params(kind): Params<String>) -> Page {
    inertia::render(
        "Dashboard/MediaKind",
        props! {
            kind => kind.clone(),
            params => serde_json::json!({ "kind": kind }),
        },
    )
}

pub async fn media_detail_page(Params((kind, id)): Params<(String, String)>) -> Page {
    inertia::render(
        "Dashboard/MediaDetail",
        props! {
            kind => kind.clone(),
            id => id.clone(),
            params => serde_json::json!({ "kind": kind, "id": id }),
        },
    )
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

pub async fn security_page() -> laravel::Result<Page> {
    let events = crate::services::storage::observability::list_security_events(200).await?;
    Ok(inertia::render("Security", props! { events }))
}

pub async fn access_events_page() -> laravel::Result<Page> {
    let events = crate::services::storage::observability::list_access_events(200).await?;
    Ok(inertia::render("AccessEvents", props! { events }))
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
    notifications_page => ("Notifications", "/api/notifications", false, vec![action("Scan alerts", "POST", "/api/notifications/scan")], crate::http::handlers::admin::notifications_index()),
    cloud_page => ("Cloud", "/api/cloud/status", false, vec![action("Sync now", "POST", "/api/cloud/sync")], crate::http::handlers::extras::cloud_status()),
    tunnel_page => ("Tunnel", "/api/tunnel/status", false, vec![action("Start tunnel", "POST", "/api/tunnel/start"), action("Stop tunnel", "POST", "/api/tunnel/stop")], crate::http::handlers::extras::tunnel_status()),
    headroom_page => ("Headroom", "/api/headroom", true, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::headroom_show()),
    pricing_page => ("Pricing", "/api/pricing", false, Vec::<serde_json::Value>::new(), crate::http::handlers::models::pricing()),
    provider_nodes_page => ("Provider Nodes", "/api/provider-nodes", false, Vec::<serde_json::Value>::new(), crate::http::handlers::provider_nodes::index()),
    dashboard_jobs_page => ("Dashboard Jobs", "/api/dashboard-jobs", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::dashboard_jobs_index()),
    queue_page => ("Queue", "/api/queue", false, Vec::<serde_json::Value>::new(), crate::http::handlers::extras::queue_status()),
    backup_page => ("Backup", "/api/backup", false, Vec::<serde_json::Value>::new(), crate::http::handlers::observability::export_backup()),
    settings_history_page => ("Settings History", "/api/settings/history", false, Vec::<serde_json::Value>::new(), crate::http::handlers::admin::settings_history()),
    tags_page => ("Tags", "/api/tags", false, Vec::<serde_json::Value>::new(), crate::http::handlers::observability::tags()),
);
