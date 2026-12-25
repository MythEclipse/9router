use laravel::prelude::*;

use crate::http::handlers::oauth;

pub fn routes(route: &mut Router) {
    route.redirect("/", "/dashboard");
    route.redirect("/welcome", "/dashboard");
    route.redirect("/login", "/dashboard/login");
    route.get("/callback", oauth::callback_page);

    route.redirect("/providers", "/dashboard/providers");
    route.redirect("/combos", "/dashboard/combos");
    route.redirect("/keys", "/dashboard/endpoint");
    route.redirect("/usage", "/dashboard/usage");
    route.redirect("/settings", "/dashboard/settings");
    route.redirect("/settings/history", "/dashboard/settings-history");
    route.redirect("/analytics", "/dashboard/usage");
    route.redirect("/logs", "/dashboard/logs");
    route.redirect("/errors", "/dashboard/error-log");
    route.redirect("/endpoints", "/dashboard/endpoint");
    route.redirect("/cli-tools", "/dashboard/cli-tools");
    route.redirect("/translator", "/dashboard/translator");
    route.redirect("/media-providers", "/dashboard/media-providers/web");
    route.redirect("/proxy-pools", "/dashboard/proxy-pools");
    route.redirect("/provider-nodes", "/dashboard/provider-nodes");
    route.redirect("/mitm", "/dashboard/mitm");
    route.redirect("/security", "/dashboard/security");
    route.redirect("/access-events", "/dashboard/access-events");
    route.redirect("/oauth", "/dashboard/oauth-providers");
    route.redirect("/notifications", "/dashboard/notifications");
    route.redirect("/tray", "/dashboard/tray");

    route.fallback(async || laravel::abort(404));
}
