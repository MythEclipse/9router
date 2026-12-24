use laravel::testing::prelude::*;

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

#[laravel::test]
async fn models_alias_custom_disabled_and_editor(app: Application) {
    let session = login(&app).await;

    app.put("/api/models/alias")
        .with_cookies_from(&session)
        .json(json!({ "aliases": { "fast": "openai/gpt-4o-mini" } }))
        .await
        .assert_ok()
        .assert_json_path("aliases.fast", json!("openai/gpt-4o-mini"));
    app.get("/api/models/alias")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("aliases.fast", json!("openai/gpt-4o-mini"));

    app.post("/api/models/custom")
        .with_cookies_from(&session)
        .json(json!({ "id": "my-model", "provider": "openai", "name": "My Model" }))
        .await
        .assert_status(201)
        .assert_json_path("model.id", json!("my-model"));
    app.get("/api/models/custom")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("models.0.id", json!("my-model"));
    app.delete("/api/models/custom")
        .with_cookies_from(&session)
        .json(json!({ "id": "my-model" }))
        .await
        .assert_ok()
        .assert_json_path("removed", json!(true));

    app.post("/api/models/disabled")
        .with_cookies_from(&session)
        .json(json!({ "models": ["openai/gpt-3.5-turbo"] }))
        .await
        .assert_ok()
        .assert_json_path("models.0", json!("openai/gpt-3.5-turbo"));

    app.post("/api/models/test")
        .with_cookies_from(&session)
        .json(json!({ "model": "openai/gpt-4o-mini" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    app.post("/api/models/catalog-sync")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    app.put("/api/model-editor")
        .with_cookies_from(&session)
        .json(json!({ "providers": ["openai"] }))
        .await
        .assert_ok()
        .assert_json_path("providers.0", json!("openai"));
}

#[laravel::test]
async fn settings_history_rollback_and_theme_locale(app: Application) {
    let session = login(&app).await;

    app.patch("/api/settings")
        .with_cookies_from(&session)
        .json(json!({ "siteName": "first" }))
        .await
        .assert_ok();

    let history = app.get("/api/settings/history").with_cookies_from(&session).await;
    history.assert_ok();
    let entries = history.json()["history"].as_array().cloned().unwrap_or_default();
    let last_id = entries
        .last()
        .and_then(|e| e.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    assert!(last_id.is_some(), "expected settings history entry");

    app.post("/api/settings/rollback")
        .with_cookies_from(&session)
        .json(json!({ "id": last_id.unwrap() }))
        .await
        .assert_ok();

    app.put("/api/theme")
        .with_cookies_from(&session)
        .json(json!({ "theme": "dark" }))
        .await
        .assert_ok()
        .assert_json_path("theme", json!("dark"));
    app.get("/api/theme")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("theme", json!("dark"));

    app.put("/api/locale")
        .with_cookies_from(&session)
        .json(json!({ "locale": "id" }))
        .await
        .assert_ok()
        .assert_json_path("locale", json!("id"));

    app.get("/api/settings/require-login")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("requireLogin", json!(true));
}

#[laravel::test]
async fn notifications_oauth_import_and_pricing(app: Application) {
    let session = login(&app).await;

    app.post("/api/notifications")
        .with_cookies_from(&session)
        .json(json!({ "title": "hello" }))
        .await
        .assert_status(201)
        .assert_json_path("title", json!("hello"));
    app.get("/api/notifications")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("notifications.0.title", json!("hello"));
    app.get("/api/notifications/alerts")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.get("/api/notifications/scan")
        .with_cookies_from(&session)
        .await
        .assert_ok();

    app.post("/api/oauth/codex/import-token")
        .with_cookies_from(&session)
        .json(json!({ "accessToken": "tok", "refreshToken": "ref" }))
        .await
        .assert_status(201)
        .assert_json_path("ok", json!(true))
        .assert_json_path("connection.provider", json!("codex"));

    app.get("/api/pricing").with_cookies_from(&session).await.assert_ok();
}

#[laravel::test]
async fn dashboard_settings_plugins_and_translator_contracts(app: Application) {
    let session = login(&app).await;

    let backup = app
        .patch("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({
            "enabled": true,
            "channel": "telegram",
            "intervalHours": 24,
            "tgChatId": "12345",
            "tgBotToken": "test-token"
        }))
        .await;
    backup.assert_ok().assert_json_path("config.hasTgToken", json!(true));
    let backup_body: serde_json::Value = backup.json();
    assert!(backup_body["config"].get("tgBotToken").is_none());

    app.patch("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "intervalHours": 0 }))
        .await
        .assert_ok()
        .assert_json_path("config.intervalHours", json!(1));
    app.patch("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "tgChatId": "not-a-chat-id" }))
        .await
        .assert_status(400);

    app.patch("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "intervalHours": 48 }))
        .await
        .assert_ok()
        .assert_json_path("config.hasTgToken", json!(true))
        .assert_json_path("config.intervalHours", json!(48));
    app.post("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "action": "test", "password": "wrong-password" }))
        .await
        .assert_status(401);
}

#[laravel::test]
async fn auto_backup_test_requires_password_and_reports_missing_delivery_config(app: Application) {
    let session = login(&app).await;

    app.post("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "action": "test", "password": "wrong-password" }))
        .await
        .assert_status(401);

    app.post("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "action": "test", "password": "123456" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(false))
        .assert_json_path("error", json!("Telegram backup not configured (bot token / chat id)"));

    app.patch("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({
            "channel": "github",
            "ghRepo": "not-a-repository",
            "ghToken": "test-token"
        }))
        .await
        .assert_ok();
    app.post("/api/settings/auto-backup")
        .with_cookies_from(&session)
        .json(json!({ "action": "test", "password": "123456" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(false))
        .assert_json_path("error", json!("GitHub repo must be in owner/repo format"));

    app.tick("auto-backup").await.unwrap();

    app.put("/api/plugins")
        .with_cookies_from(&session)
        .json(json!({ "customPlugins": { "adaptiveThinking": { "enabled": true, "models": ["openai/gpt-4o"] } } }))
        .await
        .assert_ok();
    app.get("/api/plugins")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("customPlugins.adaptiveThinking.enabled", json!(true));

    app.get("/api/translator/load?file=../../Cargo.toml")
        .with_cookies_from(&session)
        .await
        .assert_status(400);
}

#[laravel::test]
async fn error_logs_and_proxy_pool_legacy_actions(app: Application) {
    let session = login(&app).await;

    app.post("/api/error-logs")
        .with_cookies_from(&session)
        .json(json!({ "errorMessage": "test error", "stack": "trace" }))
        .await
        .assert_created();
    let logs = app.get("/api/error-logs").with_cookies_from(&session).await;
    logs.assert_ok();
    let id = logs.json()["logs"][0]["id"].as_i64().expect("error log id");
    app.get(format!("/api/error-logs/{id}"))
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("errorMessage", json!("test error"));
    app.delete("/api/error-logs")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("deletedCount", json!(1));

    let node = app
        .post("/api/provider-nodes")
        .with_cookies_from(&session)
        .json(json!({ "name": "custom", "baseUrl": "https://example.com/v1" }))
        .await;
    let node_id = node.json()["node"]["id"]
        .as_str()
        .expect("provider node id")
        .to_string();
    app.patch("/api/provider-nodes")
        .with_cookies_from(&session)
        .json(json!({ "id": node_id, "name": "updated" }))
        .await
        .assert_ok()
        .assert_json_path("node.name", json!("updated"));

    let pool = app
        .post("/api/proxy-pools")
        .with_cookies_from(&session)
        .json(json!({ "name": "pool", "proxyUrl": "http://127.0.0.1:8000" }))
        .await;
    let pool_id = pool.json()["proxyPool"]["id"]
        .as_str()
        .expect("proxy pool id")
        .to_string();
    app.put(format!("/api/proxy-pools/{pool_id}"))
        .with_cookies_from(&session)
        .json(json!({ "isActive": false }))
        .await
        .assert_ok()
        .assert_json_path("isActive", json!(false));
    app.delete("/api/proxy-pools/bulk")
        .with_cookies_from(&session)
        .json(json!({ "ids": [pool_id] }))
        .await
        .assert_ok()
        .assert_json_path("deletedCount", json!(1));

    app.post("/api/proxy-pools/netlify-deploy")
        .with_cookies_from(&session)
        .json(json!({ "projectName": "relay" }))
        .await
        .assert_status(400)
        .assert_json_path("error", json!("Netlify API token is required"));
}

#[laravel::test]
async fn proxy_import_jobs_are_available_to_dashboard_and_notification_pollers(app: Application) {
    let session = login(&app).await;
    let started = app
        .post("/api/proxy-pools/import-jobs")
        .with_cookies_from(&session)
        .json(json!({
            "entries": [{ "name": "imported", "proxyUrl": "http://proxy.example:8080" }]
        }))
        .await;
    started.assert_created();
    started.assert_json_path("status", json!("queued"));
    let job_id = started.json()["jobId"].as_str().expect("job id").to_string();

    let mut completed = false;
    for _ in 0..50 {
        let status = app
            .get(format!("/api/proxy-pools/import-jobs?id={job_id}"))
            .with_cookies_from(&session)
            .await;
        status.assert_ok();
        if status.json()["job"]["status"] == "done" {
            status
                .assert_json_path("job.counts.created", json!(1))
                .assert_json_path("job.progress", json!(100));
            completed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(completed, "proxy import job did not finish");

    app.get("/api/proxy-pools/import-jobs")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("jobs.0.jobId", json!(job_id));
}

#[laravel::test]
async fn usage_analytics_endpoints(app: Application) {
    let session = login(&app).await;
    for path in [
        "/api/usage/stats",
        "/api/usage/chart",
        "/api/usage/forecast",
        "/api/usage/leaderboard",
        "/api/usage/logs",
        "/api/usage/errors",
        "/api/usage/latency",
        "/api/usage/model-comparison",
        "/api/usage/pools",
        "/api/usage/providers",
        "/api/usage/sparks",
        "/api/usage/token-savings",
        "/api/usage/api-keys",
        "/api/usage/available-models",
        "/api/usage/ceiling",
        "/api/usage/anomalies",
        "/api/usage/request-details",
    ] {
        app.get(path).with_cookies_from(&session).await.assert_ok();
    }
}

#[laravel::test]
async fn provider_extras_and_proxy_bulk(app: Application) {
    let session = login(&app).await;

    app.get("/api/providers/client")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("providers.0.id", json!("agnes"));
    app.get("/api/providers/suggested-models")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.post("/api/providers/validate")
        .with_cookies_from(&session)
        .json(json!({ "provider": "openai", "apiKey": "k" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));
    app.post("/api/providers/test")
        .with_cookies_from(&session)
        .json(json!({ "provider": "openai" }))
        .await
        .assert_ok()
        .assert_json_path("known", json!(true));

    app.post("/api/provider-nodes/validate")
        .with_cookies_from(&session)
        .json(json!({ "name": "custom", "baseUrl": "https://example.com/v1" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    app.post("/api/proxy-pools/bulk")
        .with_cookies_from(&session)
        .json(json!({ "pools": [{ "name": "p1", "url": "http://127.0.0.1:1" }] }))
        .await
        .assert_status(201)
        .assert_json_path("count", json!(1));
}

#[laravel::test]
async fn extras_cli_tools_tunnel_memory_translator_and_queue(app: Application) {
    let session = login(&app).await;

    app.get("/api/cli-tools").with_cookies_from(&session).await.assert_ok();
    app.get("/api/cli-tools/codex-settings")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("installed", json!(false));
    app.post("/api/cli-tools/codex-settings")
        .with_cookies_from(&session)
        .json(json!({
            "baseUrl": "http://127.0.0.1:20128/v1",
            "apiKey": "test-key",
            "model": "openai/gpt-4o-mini"
        }))
        .await
        .assert_ok()
        .assert_json_path("success", json!(true));
    let status = app
        .get("/api/cli-tools/codex-settings")
        .with_cookies_from(&session)
        .await;
    status.assert_ok().assert_json_path("settings.hasApiKey", json!(true));
    assert!(status.json()["config"].get("apiKey").is_none());
    app.delete("/api/cli-tools/codex-settings")
        .with_cookies_from(&session)
        .await
        .assert_ok();

    app.post("/api/cli-tools/claude/configure")
        .with_cookies_from(&session)
        .json(json!({ "apiKey": "k" }))
        .await
        .assert_ok()
        .assert_json_path("config.baseUrl", json!("http://127.0.0.1:20128/v1"));
    app.get("/api/cli-tools/claude/config")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("env.ANTHROPIC_BASE_URL", json!("http://127.0.0.1:20128/v1"));

    app.get("/api/cloud/status")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.post("/api/cloud/sync")
        .with_cookies_from(&session)
        .json(json!({ "enabled": true }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    app.get("/api/tunnel/status")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.post("/api/tunnel/start")
        .with_cookies_from(&session)
        .json(json!({}))
        .await
        .assert_ok()
        .assert_json_path("tunnel.running", json!(true));
    app.post("/api/tunnel/stop")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("tunnel.running", json!(false));

    app.get("/api/headroom").with_cookies_from(&session).await.assert_ok();
    app.post("/api/headroom")
        .with_cookies_from(&session)
        .json(json!({ "enabled": true }))
        .await
        .assert_ok()
        .assert_json_path("value.enabled", json!(true));
    app.get("/api/plugins").with_cookies_from(&session).await.assert_ok();

    app.get("/api/translator/status")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.post("/api/translator/test")
        .with_cookies_from(&session)
        .json(json!({
            "from": "openai", "to": "claude", "model": "claude-3-5-sonnet",
            "body": { "messages": [{ "role": "user", "content": "hi" }] }
        }))
        .await
        .assert_ok()
        .assert_json_path("output.messages.0.role", json!("user"));

    app.get("/api/media-providers")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.get("/api/dashboard-jobs")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.post("/api/dashboard-jobs")
        .with_cookies_from(&session)
        .json(json!({ "type": "sync" }))
        .await
        .assert_status(201)
        .assert_json_path("status", json!("queued"));
    app.get("/api/queue").with_cookies_from(&session).await.assert_ok();
}

#[laravel::test]
async fn key_test_reset_and_password_change(app: Application) {
    let session = login(&app).await;
    let key = app::services::storage::api_keys::create(&json!({ "name": "k", "tokenLimit": 100 }))
        .await
        .unwrap();
    let id = key["id"].as_str().unwrap().to_string();
    app::services::storage::api_keys::add_usage(&id, 10, 1).await.unwrap();

    app.post(format!("/api/keys/{id}/test"))
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));
    app.post(format!("/api/keys/{id}/reset-usage"))
        .with_cookies_from(&session)
        .await
        .assert_ok();
    let after = app::services::storage::api_keys::get(&id).await.unwrap().unwrap();
    assert_eq!(after["usedTokens"], json!(0));

    app.post("/api/settings/password")
        .with_cookies_from(&session)
        .json(json!({ "currentPassword": "123456", "newPassword": "newpass1" }))
        .await
        .assert_ok();
    app.post("/api/auth/login")
        .json(json!({ "password": "newpass1" }))
        .await
        .assert_ok();
    app.post("/api/auth/login")
        .json(json!({ "password": "123456" }))
        .await
        .assert_status(401);
}

#[laravel::test]
async fn login_rate_limit_blocks_after_failures(app: Application) {
    for _ in 0..10 {
        app.post("/api/auth/login")
            .json(json!({ "password": "wrong" }))
            .await
            .assert_status(401);
    }
    app.post("/api/auth/login")
        .json(json!({ "password": "wrong" }))
        .await
        .assert_status(429);
}
