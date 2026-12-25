use laravel::testing::prelude::*;

#[laravel::test]
async fn dashboard_inertia_pages_render(app: Application) {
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
        ("/dashboard/arena", "Dashboard/Arena"),
        ("/dashboard/model-editor", "Dashboard/ModelEditor"),
        ("/dashboard/plugins", "Dashboard/Plugins"),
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
        app.get(path).await.assert_ok().assert_inertia().component(component);
    }

    app.get("/dashboard/providers/openai")
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/ProviderDetail")
        .has("id")
        .has("params");

    app.get("/dashboard/cli-tools/claude")
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/CliToolDetail")
        .has("toolId")
        .has("machineId")
        .has("params");

    app.get("/dashboard/media-providers/combo/demo")
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/MediaCombo")
        .has("id")
        .has("params");

    app.get("/dashboard/media-providers/image")
        .await
        .assert_ok()
        .assert_inertia()
        .component("Dashboard/MediaKind")
        .has("kind")
        .has("params");

    app.get("/dashboard/media-providers/image/openai")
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
        ("/plugins", "/dashboard/plugins"),
        ("/pxpipe", "/dashboard/pxpipe"),
        ("/models", "/dashboard/model-editor"),
        ("/proxy-pools", "/dashboard/proxy-pools"),
        ("/diagnostics", "/dashboard/usage?tab=health"),
        ("/mitm", "/dashboard/mitm"),
    ];
    for (path, destination) in aliases {
        app.get(path).await.assert_redirect_to(destination);
    }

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
        let response = app.get(path).await;
        response.assert_ok().assert_see("Resource");
    }
    app.get("/security").await.assert_ok().assert_see("Security");
    app.get("/tray").await.assert_ok().assert_see("Tray");
    app.get("/oauth").await.assert_ok().assert_see("OAuth");
    app.get("/access-events").await.assert_ok().assert_see("AccessEvents");
}
