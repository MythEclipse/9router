use laravel::testing::prelude::*;

#[laravel::test]
async fn dashboard_resource_pages_render(app: Application) {
    let paths = [
        "/endpoints",
        "/cli-tools",
        "/translator",
        "/media-providers",
        "/plugins",
        "/mcp",
        "/memory",
        "/notifications",
        "/cloud",
        "/tunnel",
        "/headroom",
        "/pxpipe",
        "/models",
        "/pricing",
        "/proxy-pools",
        "/provider-nodes",
        "/dashboard-jobs",
        "/queue",
        "/backup",
        "/skills",
        "/settings/history",
        "/tags",
    ];
    for path in paths {
        let response = app.get(path).await;
        response.assert_ok().assert_see("Resource");
    }
    app.get("/logs").await.assert_ok().assert_see("Logs");
    app.get("/analytics").await.assert_ok().assert_see("Analytics");
    app.get("/errors").await.assert_ok().assert_see("Errors");
    app.get("/mitm").await.assert_ok().assert_see("Mitm");
    app.get("/security").await.assert_ok().assert_see("Security");
    app.get("/diagnostics").await.assert_ok().assert_see("Diagnostics");
    app.get("/tray").await.assert_ok().assert_see("Tray");
    app.get("/oauth").await.assert_ok().assert_see("OAuth");
    app.get("/access-events").await.assert_ok().assert_see("AccessEvents");
}
