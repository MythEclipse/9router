use laravel::prelude::*;

use crate::http::handlers::dashboard;

pub fn routes(route: &mut Router) {
    route.get("/", dashboard::legacy_app);
    route.get("/login", dashboard::legacy_app);
    route.get("/dashboard", dashboard::legacy_app);
    route.get("/dashboard/{*path}", dashboard::legacy_app);
    route.redirect("/providers", "/dashboard/providers");
    route.redirect("/combos", "/dashboard/combos");
    route.redirect("/keys", "/dashboard/endpoint");
    route.redirect("/usage", "/dashboard/usage");
    route.redirect("/settings", "/dashboard/profile");
    route.get("/settings/history", dashboard::settings_history_page);
    route.redirect("/analytics", "/dashboard/usage");
    route.redirect("/logs", "/dashboard/logs");
    route.redirect("/errors", "/dashboard/error-log");
    route.get("/security", dashboard::security_page);
    route.get("/access-events", dashboard::access_events_page);
    route.redirect("/endpoints", "/dashboard/endpoint");
    route.redirect("/cli-tools", "/dashboard/cli-tools");
    route.redirect("/translator", "/dashboard/translator");
    route.redirect("/media-providers", "/dashboard/media-providers/web");
    route.redirect("/plugins", "/dashboard/plugins");
    route.get("/oauth", dashboard::oauth_page);
    route.get("/notifications", dashboard::notifications_page);
    route.get("/cloud", dashboard::cloud_page);
    route.get("/tunnel", dashboard::tunnel_page);
    route.get("/headroom", dashboard::headroom_page);
    route.redirect("/pxpipe", "/dashboard/pxpipe");
    route.redirect("/models", "/dashboard/model-editor");
    route.get("/pricing", dashboard::pricing_page);
    route.redirect("/proxy-pools", "/dashboard/proxy-pools");
    route.get("/provider-nodes", dashboard::provider_nodes_page);
    route.get("/dashboard-jobs", dashboard::dashboard_jobs_page);
    route.get("/queue", dashboard::queue_page);
    route.get("/backup", dashboard::backup_page);
    route.redirect("/diagnostics", "/dashboard/usage?tab=health");
    route.get("/tray", dashboard::tray_page);
    route.redirect("/mitm", "/dashboard/mitm");
    route.get("/tags", dashboard::tags_page);
    route.redirect("/welcome", "/dashboard");

    route.fallback(async || laravel::abort(404));
}
