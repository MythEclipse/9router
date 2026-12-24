use laravel::testing::prelude::*;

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
