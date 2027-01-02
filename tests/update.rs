use app::models::User;
use laravel::testing::prelude::*;

#[laravel::test]
async fn version_endpoint_exposes_update_metadata(app: Application) {
    app.get("/api/version").await.assert_ok().assert_json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "laravel": laravel::VERSION,
        "currentVersion": env!("CARGO_PKG_VERSION"),
        "hasUpdate": false,
        "updateCommand": "9router update",
    }));
}

#[laravel::test]
async fn version_check_and_update_require_dashboard_auth(app: Application) {
    app.get("/api/version/check").await.assert_status(401);
    app.post("/api/version/update").json(json!({})).await.assert_status(401);
}

#[laravel::test]
async fn authenticated_version_check_and_update_work_safely_in_testing(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/api/version/check")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("currentVersion", env!("CARGO_PKG_VERSION"))
        .assert_json_path("hasUpdate", false);

    app.post("/api/version/update")
        .json(json!({}))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("success", false)
        .assert_json_path("currentVersion", env!("CARGO_PKG_VERSION"));

    Ok(())
}
