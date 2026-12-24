use laravel::testing::prelude::*;
use serde_json::json;

#[laravel::test]
async fn tray_status_reports_platform_and_autostart_state(app: Application) {
    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();

    let response = app.get("/api/config/tray").with_cookies_from(&session).await;
    response
        .assert_ok()
        .assert_json_path("platform", json!(std::env::consts::OS));
    response.assert_json_path("installed", json!(false));
    response.assert_json_path("enabled", json!(false));
}
