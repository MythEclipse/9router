use laravel::testing::prelude::*;

#[laravel::test]
async fn the_dashboard_is_the_default_page(app: Application) {
    app.get("/").await.assert_redirect_to("/dashboard");
    app.get("/welcome").await.assert_redirect_to("/dashboard");
    app.get("/login").await.assert_inertia().component("Login");
    app.get("/dashboard").await.assert_redirect_to("/login");

    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();

    app.get("/dashboard")
        .with_cookies_from(&session)
        .await
        .assert_inertia()
        .component("Dashboard/Endpoint")
        .has("machineId");
}
