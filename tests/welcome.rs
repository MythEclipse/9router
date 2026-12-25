use app::models::User;
use laravel::testing::prelude::*;

#[laravel::test]
async fn the_dashboard_is_the_default_page(app: Application) -> laravel::Result<()> {
    app.get("/").await.assert_redirect_to("/dashboard");
    app.get("/welcome").await.assert_redirect_to("/dashboard");
    app.get("/login").await.assert_redirect_to("/dashboard/login");
    app.get("/dashboard").await.assert_redirect_to("/dashboard/login");

    let user = User::factory().create().await?;
    app.get("/dashboard")
        .acting_as(&user)
        .await
        .assert_redirect_to("/dashboard/endpoint");
    app.get("/dashboard/endpoint")
        .acting_as(&user)
        .await
        .assert_ok();
    Ok(())
}
