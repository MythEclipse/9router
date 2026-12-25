use laravel::testing::prelude::*;

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

#[laravel::test]
async fn unauthorized_dashboard_pages_redirect_to_login(app: Application) {
    let protected_paths = [
        "/dashboard",
        "/dashboard/endpoint",
        "/dashboard/providers",
        "/dashboard/providers/openai",
        "/dashboard/cli-tools/claude",
        "/security",
        "/access-events",
        "/oauth",
        "/tray",
        "/backup",
        "/notifications",
        "/settings/history",
    ];
    for path in protected_paths {
        app.get(path).await.assert_redirect_to("/login");
    }

    let login_res = app.get("/login").await;
    login_res.assert_ok();
    let login_html = login_res.text();
    let version = login_html
        .split(r#"type="application/json">"#)
        .nth(1)
        .and_then(|s| s.split("</script>").next())
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|page| page.get("version").and_then(serde_json::Value::as_str).map(str::to_string))
        .unwrap_or_default();

    app.get("/dashboard/usage")
        .header("x-inertia", "true")
        .header("x-inertia-version", version)
        .await
        .assert_redirect_to("/login");

    app.get("/callback").await.assert_ok();
}

#[laravel::test]
async fn dashboard_pages_allow_access_when_require_login_disabled(app: Application) {
    let session = login(&app).await;
    app.post("/api/settings/require-login")
        .with_cookies_from(&session)
        .json(json!({ "requireLogin": false }))
        .await
        .assert_ok()
        .assert_json_path("requireLogin", json!(false));

    app.get("/dashboard").await.assert_ok();
    app.get("/security").await.assert_ok();
    app.get("/api/settings").await.assert_ok();
    app.get("/api/auth/status")
        .await
        .assert_ok()
        .assert_json_path("requireLogin", json!(false));
}

#[laravel::test]
async fn dashboard_inertia_pages_render(app: Application) {
    let session = login(&app).await;
    let static_pages = [
        ("/dashboard/endpoint", "Dashboard/Endpoint"),
        ("/dashboard/providers", "Dashboard/Providers"),
        ("/dashboard/providers/new", "Dashboard/ProvidersNew"),
        ("/dashboard/combos", "Dashboard/Combos"),
        ("/dashboard/usage", "Dashboard/Usage"),
        ("/dashboard/api-key-usage", "Dashboard/ApiKeyUsage"),
        ("/dashboard/quota", "Dashboard/Quota"),
        ("/dashboard/token-saver", "Dashboard/TokenSaver"),
        ("/dashboard/cli-tools", "Dashboard/CliTools"),
        ("/dashboard/audit", "Dashboard/Audit"),
        ("/dashboard/console-log", "Dashboard/ConsoleLog"),
        ("/dashboard/error-log", "Dashboard/ErrorLog"),
        ("/dashboard/logs", "Dashboard/Logs"),
        ("/dashboard/translator", "Dashboard/Translator"),
        ("/dashboard/proxy-pools", "Dashboard/ProxyPools"),
        ("/dashboard/media-providers/web", "Dashboard/MediaWeb"),
        ("/dashboard/mitm", "Dashboard/Mitm"),
        ("/dashboard/profile", "Dashboard/Profile"),
        ("/dashboard/pxpipe", "Dashboard/Pxpipe"),
        ("/dashboard/experiments", "Dashboard/Experiments"),
        ("/dashboard/basic-chat", "Dashboard/BasicChat"),
    ];
    for (path, component) in static_pages {
        app.get(path)
            .with_cookies_from(&session)
            .await
            .assert_ok()
            .assert_inertia()
            .component(component);
    }

    app.get("/dashboard/providers/openai")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/ProviderDetail")
        .has("id")
        .has("params");

    app.get("/dashboard/cli-tools/claude")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/CliToolDetail")
        .has("toolId")
        .has("machineId")
        .has("params");

    app.get("/dashboard/media-providers/combo/demo")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/MediaCombo")
        .has("id")
        .has("params");

    app.get("/dashboard/media-providers/image")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/MediaKind")
        .has("kind")
        .has("params");

    app.get("/dashboard/media-providers/image/openai")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/MediaDetail")
        .has("kind")
        .has("id")
        .has("params");
}

#[laravel::test]
async fn dashboard_resource_pages_render(app: Application) {
    let aliases = [
        ("/providers", "/dashboard/providers"),
        ("/combos", "/dashboard/combos"),
        ("/keys", "/dashboard/endpoint"),
        ("/usage", "/dashboard/usage"),
        ("/settings", "/dashboard/profile"),
        ("/analytics", "/dashboard/usage"),
        ("/logs", "/dashboard/logs"),
        ("/errors", "/dashboard/error-log"),
        ("/endpoints", "/dashboard/endpoint"),
        ("/cli-tools", "/dashboard/cli-tools"),
        ("/translator", "/dashboard/translator"),
        ("/media-providers", "/dashboard/media-providers/web"),
        ("/pxpipe", "/dashboard/pxpipe"),
        ("/proxy-pools", "/dashboard/proxy-pools"),
        ("/diagnostics", "/dashboard/usage?tab=health"),
        ("/mitm", "/dashboard/mitm"),
    ];
    for (path, destination) in aliases {
        app.get(path).await.assert_redirect_to(destination);
    }

    let session = login(&app).await;
    let paths = [
        "/notifications",
        "/cloud",
        "/tunnel",
        "/headroom",
        "/pricing",
        "/provider-nodes",
        "/dashboard-jobs",
        "/queue",
        "/backup",
        "/settings/history",
        "/tags",
    ];
    for path in paths {
        let response = app.get(path).with_cookies_from(&session).await;
        response.assert_ok().assert_see("Resource");
    }
    app.get("/security")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("Security");
    app.get("/tray")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("Tray");
    app.get("/oauth")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("OAuth");
    app.get("/access-events")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("AccessEvents");
}
