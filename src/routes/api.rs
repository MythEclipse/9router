use laravel::prelude::*;

use crate::http::handlers::{
    auth, changelog, combos, health, keys, observability, provider_nodes, providers, proxy_pools, settings, usage, v1,
};
use crate::http::middleware::dashboard_auth;

pub fn routes(route: &mut Router) {
    // Public: liveness, dashboard auth, changelog.
    route.get("/health", health::health);
    route.get("/version", health::version);
    route.get("/init", health::init);
    route.post("/auth/login", auth::login);
    route.post("/auth/logout", auth::logout);
    route.get("/auth/status", auth::status);
    route.get("/auth/oidc/test", auth::sso_test);
    route.get("/changelog", changelog::index);
    route.get("/changelog/api", changelog::api);

    // OpenAI-compatible gateway surface (`/api/v1/*`).
    route.get("/v1/models", v1::models);
    route.get("/v1/models/{provider}/{model}", v1::retrieve_model);
    route.post("/v1/chat/completions", v1::chat_completions);
    route.post("/v1/messages", v1::messages);
    route.post("/v1/responses", v1::responses);
    route.post("/v1/embeddings", v1::embeddings);
    route.post("/v1/images/generations", v1::images);
    route.post("/v1/audio/speech", v1::audio_speech);
    route.post("/v1/audio/transcriptions", v1::audio_transcriptions);

    // Dashboard management API (session cookie guarded).
    route.middleware(dashboard_auth).group(|route| {
        route.get("/settings", settings::show);
        route.patch("/settings", settings::update);
        route.put("/settings", settings::update);

        route.get("/keys", keys::index);
        route.post("/keys", keys::store);
        route.post("/keys/bulk", keys::bulk);
        route.get("/keys/{id}", keys::show);
        route.patch("/keys/{id}", keys::update);
        route.delete("/keys/{id}", keys::destroy);

        route.get("/combos", combos::index);
        route.post("/combos", combos::store);
        route.get("/combos/presets", combos::presets);
        route.get("/combos/{id}", combos::show);
        route.patch("/combos/{id}", combos::update);
        route.delete("/combos/{id}", combos::destroy);
        route.post("/combos/{id}/duplicate", combos::duplicate);

        route.get("/providers", providers::index);
        route.post("/providers", providers::store);
        route.get("/providers/{id}", providers::show);
        route.patch("/providers/{id}", providers::update);
        route.delete("/providers/{id}", providers::destroy);

        route.get("/provider-nodes", provider_nodes::index);
        route.post("/provider-nodes", provider_nodes::store);
        route.get("/provider-nodes/{id}", provider_nodes::show);
        route.patch("/provider-nodes/{id}", provider_nodes::update);
        route.delete("/provider-nodes/{id}", provider_nodes::destroy);

        route.get("/proxy-pools", proxy_pools::index);
        route.post("/proxy-pools", proxy_pools::store);
        route.get("/proxy-pools/{id}", proxy_pools::show);
        route.patch("/proxy-pools/{id}", proxy_pools::update);
        route.delete("/proxy-pools/{id}", proxy_pools::destroy);

        route.get("/usage", usage::index);
        route.get("/usage/daily", observability::usage_daily);
        route.get("/metrics", usage::metrics);
        route.get("/models", v1::catalog);

        route.get("/request-details", observability::request_details);
        route.post("/request-details", observability::store_request_detail);
        route.delete("/request-details", observability::clear_request_details);
        route.get("/security/events", observability::security_events);
        route.post("/security/events", observability::store_security_event);
        route.get("/access-events", observability::access_events);
        route.get("/error-logs", observability::error_logs);
        route.post("/error-logs", observability::store_error_log);
        route.get("/tags", observability::tags);
        route.get("/backup", observability::export_backup);
        route.post("/backup/import", observability::import_backup);
    });
}
