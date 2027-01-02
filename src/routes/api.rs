use laravel::cookie::EncryptCookies;
use laravel::prelude::*;
use laravel::session::StartSession;

use crate::http::handlers::{
    admin, auth, changelog, cli_tools, combos, extras, health, keys, models, oauth, observability, provider_nodes,
    providers, proxy_import_jobs, proxy_pools, settings, translator_dumps, usage, v1, v1_compat,
};
use crate::http::middleware::dashboard_auth;

fn v1_routes(route: &mut Router) {
    // OpenAI-compatible gateway surface (`/v1/*`) and Gemini (`/v1beta/*`).
    // Long-running agentic clients send large contexts/tool outputs and wait past Laravel's
    // 30s default handler timeout and 2 MB body limit.
    route
        .middleware((
            laravel::http::middleware::Timeout::after(10.minutes()),
            laravel::http::middleware::LimitBody::megabytes(50),
        ))
        .group(|route| {
            route.get("/v1", v1_compat::root);
            route.get("/v1/models", v1::models);
            route.get("/v1/models/info", v1_compat::models_info);
            route.get("/v1/models/{model}", v1::retrieve_bare_model);
            route.get("/v1/models/{provider}/{model}", v1::retrieve_model);
            route.post("/v1/chat/completions", v1::chat_completions);
            route.post("/v1/messages", v1::messages);
            route.post("/v1/messages/count_tokens", v1_compat::count_tokens);
            route.post("/v1/responses", v1::responses);
            route.post("/v1/responses/compact", v1_compat::compact_responses);
            route.post("/v1/compress", v1_compat::compress_context);
            route.post("/v1/context/compress", v1_compat::compress_context);
            route.post("/v1/checkpoints", v1_compat::store_checkpoint);
            route.get("/v1/checkpoints", v1_compat::list_checkpoints);
            route.get("/v1/checkpoints/{id}", v1_compat::show_checkpoint);
            route.delete("/v1/checkpoints/{id}", v1_compat::destroy_checkpoint);
            route.post("/v2/checkpoints", v1_compat::store_checkpoint);
            route.get("/v2/checkpoints", v1_compat::list_checkpoints);
            route.get("/v2/checkpoints/{id}", v1_compat::show_checkpoint);
            route.delete("/v2/checkpoints/{id}", v1_compat::destroy_checkpoint);
            route.post("/v1/embeddings", v1::embeddings);
            route.post("/v1/images/generations", v1::images);
            route.post("/v1/audio/speech", v1::audio_speech);
            route
                .post("/v1/audio/transcriptions", v1::audio_transcriptions)
                .middleware(laravel::http::middleware::LimitUploads::megabytes(50));
            route.get("/v1/audio/voices", v1_compat::audio_voices);
            route.post("/v1/files", v1_compat::store_file);
            route.get("/v1/files", v1_compat::list_files);
            route.get("/v1/files/{id}", v1_compat::show_file);
            route.delete("/v1/files/{id}", v1_compat::destroy_file);
            route.post("/v1/batches", v1_compat::store_batch);
            route.get("/v1/batches", v1_compat::list_batches);
            route.get("/v1/batches/{id}", v1_compat::show_batch);
            route.post("/v1/batches/{id}/cancel", v1_compat::cancel_batch);
            route.delete("/v1/batches/{id}", v1_compat::destroy_batch);
            route.post("/v1/search", v1_compat::search);
            route.post("/v1/web/fetch", v1_compat::web_fetch);
            route.post("/v1/videos/generations", v1_compat::video_generations);
            route.post("/v1/videos/edits", v1_compat::video_edits);
            route.post("/v1/videos/extensions", v1_compat::video_extensions);
            route.get("/v1/videos/{id}", v1_compat::video_show);
            route.get("/v1/streams/{id}", v1_compat::stream_show);
            route.post("/v1/code/sessions/{id}/worker/{worker}", v1_compat::code_session_worker);
            route.post("/v1/systemone", v1_compat::systemone);
            route.post("/v1/api/chat", v1_compat::api_chat);
            route.get("/v1beta/models", v1_compat::v1beta_models);
            route.post("/v1beta/models/{model}", v1_compat::v1beta_model);
        });
}

pub fn routes(route: &mut Router) {
    // Mount OpenAI/Anthropic/Gemini compatibility endpoints at root (`/v1/*`, `/v1beta/*`).
    v1_routes(route);
    // Also alias `/v1/v1/*` for Anthropic SDK / Claude Code clients configured with `ANTHROPIC_BASE_URL=.../v1`.
    route.prefix("/v1").group(v1_routes);

    // Mount all API endpoints (including `/api/v1/*` and management routes) under `/api`.
    route.prefix("/api").group(|route| {
        // Public: liveness, dashboard auth, changelog.
        route.get("/health", health::health);
        route.get("/version", health::version);
        route.get("/init", health::init);
        route.post("/auth/login", auth::login);
        route.post("/auth/logout", auth::logout);
        route
            .middleware((EncryptCookies::except(["auth_token"]), StartSession))
            .group(|route| {
                route.get("/auth/status", auth::status);
            });
        route.get("/auth/oidc/test", auth::sso_test);
        route.post("/auth/oidc/test", auth::sso_test);
        route.post("/auth/saml/test", auth::sso_test);
        route.get("/changelog", changelog::index);
        route.get("/changelog/api", changelog::api);

        v1_routes(route);
        route.prefix("/v1").group(v1_routes);

        // Dashboard management API (session cookie or Halogen User session guarded).
        route
            .middleware((EncryptCookies::except(["auth_token"]), StartSession, dashboard_auth))
            .group(|route| {
                route.get("/settings", settings::show);
                route.patch("/settings", settings::update);
                route.put("/settings", settings::update);

                route.get("/keys", keys::index);
                route.post("/keys", keys::store);
                route.post("/keys/bulk", keys::bulk);
                route.patch("/keys/bulk", keys::bulk);
                route.get("/keys/{id}", keys::show);
                route.patch("/keys/{id}", keys::update);
                route.put("/keys/{id}", keys::update);
                route.delete("/keys/{id}", keys::destroy);
                route.post("/keys/{id}/test", keys::test_key);
                route.post("/keys/{id}/validate", keys::test_key);
                route.post("/keys/{id}/reset-usage", keys::reset_usage);

                route.get("/combos", combos::index);
                route.post("/combos", combos::store);
                route.get("/combos/presets", combos::presets);
                route.post("/combos/presets", combos::presets);
                route.get("/combos/{id}", combos::show);
                route.patch("/combos/{id}", combos::update);
                route.put("/combos/{id}", combos::update);
                route.delete("/combos/{id}", combos::destroy);
                route.post("/combos/{id}/duplicate", combos::duplicate);

                route.get("/providers", providers::index);
                route.post("/providers", providers::store);
                route.get("/providers/client", providers::client);
                route.get("/providers/suggested-models", providers::suggested_models);
                route.get("/providers/kilo/free-models", providers::kilo_free_models);
                route.get("/providers/web-login", providers::web_login_status);
                route.post("/providers/web-login", providers::web_login_start);
                route.delete("/providers/web-login", providers::web_login_cancel);
                route.post("/providers/validate", providers::validate);
                route.post("/providers/test", providers::test);
                route.post("/providers/test-batch", extras::providers_test_batch);
                route.get("/providers/{id}", providers::show);
                route.patch("/providers/{id}", providers::update);
                route.put("/providers/{id}", providers::update);
                route.delete("/providers/{id}", providers::destroy);
                route.get("/providers/{id}/models", providers::models);
                route.post("/providers/{id}/test", providers::test_connection);
                route.get("/providers/{id}/overrides", providers::overrides_show);
                route.put("/providers/{id}/overrides", providers::overrides_update);
                route.patch("/providers/{id}/overrides", providers::overrides_update);

                route.get("/provider-nodes", provider_nodes::index);
                route.post("/provider-nodes", provider_nodes::store);
                route.patch("/provider-nodes", provider_nodes::update_from_body);
                route.get("/provider-nodes/{id}", provider_nodes::show);
                route.patch("/provider-nodes/{id}", provider_nodes::update);
                route.put("/provider-nodes/{id}", provider_nodes::update);
                route.delete("/provider-nodes/{id}", provider_nodes::destroy);
                route.post("/provider-nodes/validate", provider_nodes::validate);

                route.get("/proxy-pools", proxy_pools::index);
                route.post("/proxy-pools", proxy_pools::store);
                route.post("/proxy-pools/bulk", proxy_pools::bulk);
                route.delete("/proxy-pools/bulk", proxy_pools::bulk_destroy);
                route.get("/proxy-pools/import-jobs", proxy_import_jobs::index);
                route.post("/proxy-pools/import-jobs", proxy_import_jobs::store);
                route.delete("/proxy-pools/import-jobs", proxy_import_jobs::destroy);
                route.post("/proxy-pools/netlify-deploy", proxy_pools::netlify_deploy);
                route.post("/proxy-pools/vercel-deploy", proxy_pools::vercel_deploy);
                route.post("/proxy-pools/cloudflare-deploy", proxy_pools::cloudflare_deploy);
                route.post("/proxy-pools/redeploy-outdated", proxy_pools::redeploy_outdated);
                route.get("/proxy-pools/{id}", proxy_pools::show);
                route.patch("/proxy-pools/{id}", proxy_pools::update);
                route.put("/proxy-pools/{id}", proxy_pools::update);
                route.delete("/proxy-pools/{id}", proxy_pools::destroy);
                route.post("/proxy-pools/{id}/test", proxy_pools::test);
                route
                    .post("/proxy-pools/{id}/redeploy", proxy_pools::redeploy)
                    .middleware(laravel::http::middleware::Timeout::after(2.minutes()));
                route
                    .post("/proxy-pools/{id}/rotate", proxy_pools::rotate)
                    .middleware(laravel::http::middleware::Timeout::after(2.minutes()));

                route.get("/usage", usage::index);
                route.get("/usage/daily", observability::usage_daily);
                route.get("/usage/stats", usage::stats);
                route.get("/usage/stream", usage::stream);
                route.get("/usage/chart", usage::chart);
                route.get("/usage/forecast", usage::forecast);
                route.get("/usage/leaderboard", usage::leaderboard);
                route.get("/usage/logs", usage::logs);
                route.get("/usage/history", usage::logs);
                route.get("/usage/errors", usage::errors);
                route.get("/usage/latency", usage::latency);
                route.get("/usage/model-comparison", usage::model_comparison);
                route.get("/usage/pools", usage::pools);
                route.get("/usage/providers", usage::providers_usage);
                route.get("/usage/sparks", usage::sparks);
                route.get("/usage/token-savings", usage::token_savings);
                route.get("/usage/api-keys", usage::by_api_key);
                route.get("/usage/available-models", usage::available_models);
                route.get("/usage/ceiling", usage::ceiling);
                route.get("/usage/anomalies", usage::anomalies);
                route.get("/usage/request-logs", usage::request_details);
                route.get("/usage/request-details", usage::request_details);
                route.get("/usage/request-details/{id}", usage::request_detail_show);
                route.get("/usage/antigravity-tier", usage::antigravity_tier);
                route.get("/usage/{id}", usage::connection_usage);
                route.post("/usage/{id}/claude-reset", usage::claude_reset);
                route.get("/usage/{id}/codex-reset-credits", usage::codex_reset_credits_get);
                route.post("/usage/{id}/codex-reset-credits", usage::codex_reset_credits_post);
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
                route.delete("/error-logs", observability::clear_error_logs);
                route.get("/error-logs/{id}", observability::error_log_show);
                route.get("/tags", observability::tags);
                route.get("/backup", observability::export_backup);
                route.post("/backup/import", observability::import_backup);

                // Models, pricing, model editor.
                route.get("/models/alias", models::alias_index);
                route.put("/models/alias", models::alias_update);
                route.post("/models/alias", models::alias_update);
                route.delete("/models/alias", models::alias_destroy);
                route.get("/models/custom", models::custom_index);
                route.post("/models/custom", models::custom_store);
                route.delete("/models/custom", models::custom_destroy);
                route.get("/models/disabled", models::disabled_index);
                route.put("/models/disabled", models::disabled_update);
                route.post("/models/disabled", models::disabled_update);
                route.delete("/models/disabled", models::disabled_destroy);
                route.get("/models/availability", models::availability);
                route.post("/models/availability", models::availability);
                route.post("/models/test", models::test_model);
                route.post("/models/catalog-sync", models::catalog_sync);
                route.get("/pricing", models::pricing);
                route.patch("/pricing", models::pricing_update);
                route.delete("/pricing", models::pricing_destroy);

                // Settings extras, theme, locale, notifications, shutdown.
                route.get("/settings/history", admin::settings_history);
                route.post("/settings/rollback", admin::settings_rollback);
                route.get("/settings/export", admin::settings_export);
                route.get("/settings/auto-backup", admin::auto_backup_show);
                route.patch("/settings/auto-backup", admin::auto_backup_update);
                route.put("/settings/auto-backup", admin::auto_backup_update);
                route.post("/settings/auto-backup", admin::auto_backup_test);
                route.get("/settings/require-login", admin::require_login_show);
                route.post("/settings/require-login", admin::require_login_update);
                route.put("/settings/require-login", admin::require_login_update);
                route.post("/settings/proxy-test", admin::proxy_test);
                route.post("/settings/password", admin::password_change);
                route.get("/theme", admin::theme_show);
                route.put("/theme", admin::theme_update);
                route.post("/theme", admin::theme_update);
                route.get("/locale", admin::locale_show);
                route.put("/locale", admin::locale_update);
                route.post("/locale", admin::locale_update);
                route.post("/shutdown", admin::shutdown);
                route.get("/version/check", health::version_check);
                route.post("/version/update", health::version_update);
                route.post("/version/shutdown", admin::shutdown);
                route.get("/notifications", admin::notifications_index);
                route.post("/notifications", admin::notifications_store);
                route.get("/notifications/alerts", admin::notifications_alerts);
                route.get("/notifications/scan", admin::notifications_scan);
                route.post("/notifications/scan", admin::notifications_scan);
                route.get("/oauth/{provider}", oauth::status);
                route.get("/oauth/xiaomi-mimo/login/status", oauth::xiaomi_login_status);
                route.post("/oauth/xiaomi-mimo/login/start", oauth::xiaomi_login_start);
                route.get("/oauth/{provider}/{action}", oauth::get_action);
                route.post("/oauth/{provider}/{action}", oauth::post_action);

                // CLI tools, cloud, tunnel, generic config groups, translator, media, jobs.
                route.get("/cli-tools", extras::cli_tools_index);
                route.get("/cli-tools/all-statuses", cli_tools::all_statuses);
                route.get("/cli-tools/hermes-profiles", cli_tools::hermes_profiles);
                route.get("/cli-tools/codex-profiles", cli_tools::codex_profiles);
                route.post("/cli-tools/codex-profiles", cli_tools::codex_profile_store);
                route.delete("/cli-tools/codex-profiles", cli_tools::codex_profile_destroy);
                route.get("/cli-tools/provider-catalogue", extras::cli_tools_provider_catalogue);
                route.get("/audit-log", extras::audit_log);
                route.get("/settings/database", observability::export_backup);
                route.post("/settings/database", observability::import_backup);
                route.get("/token-saver/cache-stats", extras::token_saver_cache_stats);
                route.get("/headroom/status", extras::headroom_status);
                route.get("/headroom/extras", extras::headroom_status);
                route.post("/headroom/extras", extras::headroom_action);
                route.delete("/headroom/extras", extras::headroom_action);
                route.post("/headroom/start", extras::headroom_action);
                route.post("/headroom/stop", extras::headroom_action);
                route.post("/headroom/restart", extras::headroom_action);
                route.get("/pxpipe/status", extras::pxpipe_status);
                route.get("/pxpipe/health", extras::pxpipe_status);
                route.get("/pxpipe/stats", extras::pxpipe_status);
                route.get("/pxpipe/logs", extras::pxpipe_status);
                route.post("/pxpipe/{action}", extras::pxpipe_action);
                route.get("/media-providers/tts/voices", extras::tts_voices);
                route.get("/media-providers/tts/elevenlabs/voices", extras::tts_elevenlabs_voices);
                route.get("/media-providers/tts/elevenlabs/models", extras::tts_elevenlabs_models);
                route.get("/media-providers/tts/deepgram/voices", extras::tts_deepgram_voices);
                route.get("/media-providers/tts/inworld/voices", extras::tts_inworld_voices);
                route.get("/media-providers/tts/minimax/voices", extras::tts_minimax_voices);
                route.post("/tunnel/enable", extras::tunnel_start);
                route.post("/tunnel/disable", extras::tunnel_stop);
                route.get("/tunnel/tailscale-check", extras::tunnel_tailscale_check);
                route.post("/tunnel/tailscale-check", extras::tunnel_tailscale_check);
                route.post("/tunnel/tailscale-install", extras::tunnel_tailscale_install);
                route.post("/tunnel/tailscale-enable", extras::tunnel_start);
                route.post("/tunnel/tailscale-disable", extras::tunnel_stop);
                route.get("/cli-tools/antigravity-mitm", crate::http::handlers::mitm::cli_status);
                route.post("/cli-tools/antigravity-mitm", crate::http::handlers::mitm::cli_start);
                route.delete("/cli-tools/antigravity-mitm", crate::http::handlers::mitm::cli_stop);
                route.get(
                    "/cli-tools/antigravity-mitm/alias",
                    crate::http::handlers::mitm::alias_index,
                );
                route.put(
                    "/cli-tools/antigravity-mitm/alias",
                    crate::http::handlers::mitm::alias_update,
                );
                route.post(
                    "/cli-tools/antigravity-mitm/alias",
                    crate::http::handlers::mitm::alias_update,
                );
                route.post("/cli-tools/{tool}/configure", extras::cli_tool_configure);
                route.get("/cli-tools/{tool}/config", extras::cli_tool_config);
                route.get("/cli-tools/{tool}", cli_tools::show);
                route.post("/cli-tools/{tool}", cli_tools::update);
                route.patch("/cli-tools/{tool}", cli_tools::update);
                route.delete("/cli-tools/{tool}", cli_tools::destroy);
                route.get("/cloud/status", extras::cloud_status);
                route.post("/cloud/sync", extras::cloud_sync);
                route.get("/tunnel/status", extras::tunnel_status);
                route.post("/tunnel/start", extras::tunnel_start);
                route.post("/tunnel/stop", extras::tunnel_stop);
                route.get("/headroom", extras::headroom_show);
                route.post("/headroom", extras::headroom_update);
                route.get("/pxpipe", extras::pxpipe_show);
                route.post("/pxpipe", extras::pxpipe_update);
                route.get("/config/tray", crate::http::handlers::tray::show);
                route.post("/config/tray/install", crate::http::handlers::tray::install);
                route.post("/config/tray/uninstall", crate::http::handlers::tray::uninstall);
                route.get("/config/{group}", extras::config_show);
                route.post("/config/{group}", extras::config_update);
                route.get("/mitm", crate::http::handlers::mitm::status);
                route.post("/mitm", crate::http::handlers::mitm::update);
                route.get("/mitm/cert", crate::http::handlers::mitm::cert_download);
                route.delete("/mitm/cert", crate::http::handlers::mitm::cert_delete);
                route.post("/mitm/cert/generate", crate::http::handlers::mitm::cert_generate);
                route.post("/mitm/cert/host", crate::http::handlers::mitm::cert_host);
                route.post("/mitm/cert/host/{host}", crate::http::handlers::mitm::cert_host_path);
                route.get("/translator/status", extras::translator_status);
                route.post("/translator/test", extras::translator_test);
                route.post("/translator/translate", extras::translator_translate);
                route.post("/translator/send", extras::translator_translate);
                route.get("/translator/load", translator_dumps::load);
                route.post("/translator/save", translator_dumps::save);
                route.get("/translator/console-logs", extras::console_logs_index);
                route.delete("/translator/console-logs", extras::console_logs_clear);
                route.get("/translator/console-logs/stream", extras::console_logs_stream);
                route.get("/media-providers", extras::media_providers);
                route.post("/media-providers", extras::media_providers_update);
                route.get("/dashboard-jobs", extras::dashboard_jobs_index);
                route.post("/dashboard-jobs", extras::dashboard_jobs_store);
                route.delete("/dashboard-jobs", extras::dashboard_jobs_destroy);
                route.post("/dashboard/chat/completions", v1::chat_completions);
                route.get("/queue", extras::queue_status);
            });
    });
}
