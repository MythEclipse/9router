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
    route.get("/welcome", welcome::show);

    route.fallback(async || laravel::abort(404));
}
