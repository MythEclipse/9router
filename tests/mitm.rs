use laravel::testing::prelude::*;
use serde_json::json;

#[laravel::test]
async fn mitm_certificate_lifecycle_and_settings(app: Application) {
    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();

    app.get("/api/mitm")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("port", json!(20129));

    app.post("/api/mitm/cert/generate")
        .with_cookies_from(&session)
        .await
        .assert_status(201)
        .assert_json_path("ca.exists", json!(true));

    let cert = app.get("/api/mitm/cert").with_cookies_from(&session).await;
    cert.assert_ok().assert_see("BEGIN CERTIFICATE");

    app.post("/api/mitm/cert/host")
        .with_cookies_from(&session)
        .json(json!({ "host": "api.example.test" }))
        .await
        .assert_status(201)
        .assert_json_path("certificate.host", json!("api.example.test"));

    app.post("/api/mitm/cert/host")
        .with_cookies_from(&session)
        .json(json!({ "host": "../bad host" }))
        .await
        .assert_status(400);

    app.post("/api/config/mitm")
        .with_cookies_from(&session)
        .json(json!({ "enabled": true, "port": 20130 }))
        .await
        .assert_ok()
        .assert_json_path("value.enabled", json!(true))
        .assert_json_path("value.port", json!(20130));

    app.get("/api/config/mitm")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("value.enabled", json!(true));

    app.delete("/api/mitm/cert")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.get("/api/mitm")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("ca.exists", json!(false));
}
