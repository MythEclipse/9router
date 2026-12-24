use laravel::testing::prelude::*;

#[laravel::test]
async fn the_dashboard_is_the_default_page(app: Application) {
    app.get("/").await.assert_inertia().component("LegacyApp");
    app.get("/welcome").await.assert_redirect_to("/dashboard");
}
