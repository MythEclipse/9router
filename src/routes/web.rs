use laravel::prelude::*;

use crate::http::handlers::{dashboard, welcome};

pub fn routes(route: &mut Router) {
    route.get("/", dashboard::dashboard);
    route.get("/login", dashboard::login);
    route.get("/providers", dashboard::providers_page);
    route.get("/combos", dashboard::combos_page);
    route.get("/keys", dashboard::keys_page);
    route.get("/usage", dashboard::usage_page);
    route.get("/settings", dashboard::settings_page);
    route.get("/settings/history", dashboard::settings_history_page);
    route.get("/analytics", dashboard::analytics_page);
    route.get("/logs", dashboard::logs_page);
    route.get("/errors", dashboard::errors_page);
    route.get("/security", dashboard::security_page);
    route.get("/access-events", dashboard::access_events_page);
    route.get("/endpoints", dashboard::endpoints_page);
    route.get("/cli-tools", dashboard::cli_tools_page);
    route.get("/translator", dashboard::translator_page);
    route.get("/media-providers", dashboard::media_providers_page);
    route.get("/plugins", dashboard::plugins_page);
    route.get("/mcp", dashboard::mcp_page);
    route.get("/memory", dashboard::memory_page);
    route.get("/oauth", dashboard::oauth_page);
    route.get("/notifications", dashboard::notifications_page);
    route.get("/cloud", dashboard::cloud_page);
    route.get("/tunnel", dashboard::tunnel_page);
    route.get("/headroom", dashboard::headroom_page);
    route.get("/pxpipe", dashboard::pxpipe_page);
    route.get("/models", dashboard::models_page);
    route.get("/pricing", dashboard::pricing_page);
    route.get("/proxy-pools", dashboard::proxy_pools_page);
    route.get("/provider-nodes", dashboard::provider_nodes_page);
    route.get("/dashboard-jobs", dashboard::dashboard_jobs_page);
    route.get("/queue", dashboard::queue_page);
    route.get("/backup", dashboard::backup_page);
    route.get("/diagnostics", dashboard::diagnostics_page);
    route.get("/tray", dashboard::tray_page);
    route.get("/mitm", dashboard::mitm_page);
    route.get("/skills", dashboard::skills_page);
    route.get("/tags", dashboard::tags_page);
    route.get("/welcome", welcome::show);

    // Pre-migration /dashboard/* URL aliases so old bookmarks and links keep working.
    route.prefix("/dashboard").group(|route| {
        route.get("/", dashboard::dashboard);
        route.get("/endpoint", dashboard::endpoints_page);
        route.get("/providers", dashboard::providers_page);
        route.get("/combos", dashboard::combos_page);
        route.get("/keys", dashboard::keys_page);
        route.get("/usage", dashboard::usage_page);
        route.get("/analytics", dashboard::analytics_page);
        route.get("/logs", dashboard::logs_page);
        route.get("/console-log", dashboard::logs_page);
        route.get("/error-log", dashboard::errors_page);
        route.get("/cli-tools", dashboard::cli_tools_page);
        route.get("/translator", dashboard::translator_page);
        route.get("/proxy-pools", dashboard::proxy_pools_page);
        route.get("/settings", dashboard::settings_page);
        route.get("/oauth", dashboard::oauth_page);
        route.get("/mitm", dashboard::mitm_page);
    });

    route.fallback(async || laravel::abort(404));
}
