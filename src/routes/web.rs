use laravel::prelude::*;

use crate::http::handlers::dashboard;
use crate::http::middleware::dashboard_web_auth;

pub fn routes(route: &mut Router) {
    route.redirect("/", "/dashboard");
    route.inertia("/login", "Login");
    route.inertia("/callback", "Callback");

    route.middleware(dashboard_web_auth).group(|route| {
        route.get("/dashboard", dashboard::endpoint_page);
        route.get("/dashboard/endpoint", dashboard::endpoint_page);

        route.inertia("/dashboard/providers", "Dashboard/Providers");
        route.inertia("/dashboard/providers/new", "Dashboard/ProvidersNew");
        route.get("/dashboard/providers/{id}", dashboard::provider_detail_page);

        route.inertia("/dashboard/combos", "Dashboard/Combos");
        route.inertia("/dashboard/usage", "Dashboard/Usage");
        route.inertia("/dashboard/api-key-usage", "Dashboard/ApiKeyUsage");
        route.inertia("/dashboard/quota", "Dashboard/Quota");
        route.inertia("/dashboard/token-saver", "Dashboard/TokenSaver");

        route.get("/dashboard/cli-tools", dashboard::cli_tools_page);
        route.get("/dashboard/cli-tools/{tool_id}", dashboard::cli_tool_detail_page);

        route.inertia("/dashboard/audit", "Dashboard/Audit");
        route.inertia("/dashboard/console-log", "Dashboard/ConsoleLog");
        route.inertia("/dashboard/error-log", "Dashboard/ErrorLog");
        route.inertia("/dashboard/logs", "Dashboard/Logs");
        route.inertia("/dashboard/translator", "Dashboard/Translator");
        route.inertia("/dashboard/proxy-pools", "Dashboard/ProxyPools");

        route.inertia("/dashboard/media-providers/web", "Dashboard/MediaWeb");
        route.get("/dashboard/media-providers/combo/{id}", dashboard::media_combo_page);
        route.get("/dashboard/media-providers/{kind}/{id}", dashboard::media_detail_page);
        route.get("/dashboard/media-providers/{kind}", dashboard::media_kind_page);

        route.inertia("/dashboard/mitm", "Dashboard/Mitm");
        route.inertia("/dashboard/profile", "Dashboard/Profile");
        route.inertia("/dashboard/pxpipe", "Dashboard/Pxpipe");
        route.inertia("/dashboard/experiments", "Dashboard/Experiments");
        route.inertia("/dashboard/basic-chat", "Dashboard/BasicChat");

        route.get("/settings/history", dashboard::settings_history_page);
        route.get("/security", dashboard::security_page);
        route.get("/access-events", dashboard::access_events_page);
        route.get("/oauth", dashboard::oauth_page);
        route.get("/notifications", dashboard::notifications_page);
        route.get("/cloud", dashboard::cloud_page);
        route.get("/tunnel", dashboard::tunnel_page);
        route.get("/headroom", dashboard::headroom_page);
        route.get("/pricing", dashboard::pricing_page);
        route.get("/provider-nodes", dashboard::provider_nodes_page);
        route.get("/dashboard-jobs", dashboard::dashboard_jobs_page);
        route.get("/queue", dashboard::queue_page);
        route.get("/backup", dashboard::backup_page);
        route.get("/tray", dashboard::tray_page);
        route.get("/tags", dashboard::tags_page);
    });

    route.redirect("/providers", "/dashboard/providers");
    route.redirect("/combos", "/dashboard/combos");
    route.redirect("/keys", "/dashboard/endpoint");
    route.redirect("/usage", "/dashboard/usage");
    route.redirect("/settings", "/dashboard/profile");
    route.redirect("/analytics", "/dashboard/usage");
    route.redirect("/logs", "/dashboard/logs");
    route.redirect("/errors", "/dashboard/error-log");
    route.redirect("/endpoints", "/dashboard/endpoint");
    route.redirect("/cli-tools", "/dashboard/cli-tools");
    route.redirect("/translator", "/dashboard/translator");
    route.redirect("/media-providers", "/dashboard/media-providers/web");
    route.redirect("/pxpipe", "/dashboard/pxpipe");
    route.redirect("/proxy-pools", "/dashboard/proxy-pools");
    route.redirect("/diagnostics", "/dashboard/usage?tab=health");
    route.redirect("/mitm", "/dashboard/mitm");
    route.redirect("/welcome", "/dashboard");

    route.fallback(async || laravel::abort(404));
}
