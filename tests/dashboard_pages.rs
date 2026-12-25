use app::models::User;
use laravel::testing::prelude::*;

#[laravel::test]
fn panel_boots(_app: Application) {
    halogen::testing::assert_panel_boots(&app::admin::panel());
}

#[laravel::test]
async fn unauthorized_dashboard_pages_redirect_to_login(app: Application) {
    let protected_paths = [
        "/dashboard",
        "/dashboard/endpoint",
        "/dashboard/providers",
        "/dashboard/providers/new",
        "/dashboard/combos",
        "/dashboard/usage",
        "/dashboard/quota",
        "/dashboard/token-saver",
        "/dashboard/cli-tools",
        "/dashboard/audit",
        "/dashboard/console-log",
        "/dashboard/error-log",
        "/dashboard/logs",
        "/dashboard/translator",
        "/dashboard/proxy-pools",
        "/dashboard/mitm",
        "/dashboard/settings",
        "/dashboard/media-providers/web",
        "/dashboard/users",
    ];
    for path in protected_paths {
        app.get(path).await.assert_redirect_to("/dashboard/login");
    }

    app.get("/api/settings")
        .await
        .assert_status(401)
        .assert_header("x-auth-redirect", "/dashboard/login");
    app.get("/dashboard/login").await.assert_ok();
    app.get("/callback").await.assert_ok().assert_see("oauth_callback");
}

#[laravel::test]
async fn authenticated_user_can_open_all_custom_pages_and_api(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    app.get("/dashboard")
        .acting_as(&user)
        .await
        .assert_redirect_to("/dashboard/endpoint");

    let pages = [
        "/dashboard/endpoint",
        "/dashboard/providers",
        "/dashboard/providers/new",
        "/dashboard/providers/openai",
        "/dashboard/combos",
        "/dashboard/usage",
        "/dashboard/api-key-usage",
        "/dashboard/quota",
        "/dashboard/token-saver",
        "/dashboard/cli-tools",
        "/dashboard/cli-tools/claude",
        "/dashboard/audit",
        "/dashboard/console-log",
        "/dashboard/error-log",
        "/dashboard/logs",
        "/dashboard/translator",
        "/dashboard/proxy-pools",
        "/dashboard/mitm",
        "/dashboard/settings",
        "/dashboard/media-providers/web",
        "/dashboard/media-providers/image",
        "/dashboard/users",
        "/dashboard/profile",
    ];
    for page_path in pages {
        app.get(page_path).acting_as(&user).await.assert_ok();
    }

    // Verified Halogen User session automatically authenticates /api/* without auth_token cookie.
    app.get("/api/auth/status")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_json_path("authenticated", true)
        .assert_json_path("role", "admin");
    app.get("/api/settings").acting_as(&user).await.assert_ok();
    app.get("/api/providers").acting_as(&user).await.assert_ok();
    app.get("/api/keys").acting_as(&user).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn legacy_shorthand_redirects_still_work(app: Application) {
    let aliases = [
        ("/providers", "/dashboard/providers"),
        ("/combos", "/dashboard/combos"),
        ("/keys", "/dashboard/endpoint"),
        ("/usage", "/dashboard/usage"),
        ("/settings", "/dashboard/settings"),
        ("/analytics", "/dashboard/usage"),
        ("/logs", "/dashboard/logs"),
        ("/errors", "/dashboard/error-log"),
        ("/endpoints", "/dashboard/endpoint"),
        ("/cli-tools", "/dashboard/cli-tools"),
        ("/translator", "/dashboard/translator"),
        ("/media-providers", "/dashboard/media-providers/web"),
        ("/proxy-pools", "/dashboard/proxy-pools"),
        ("/mitm", "/dashboard/mitm"),
    ];
    for (path, destination) in aliases {
        app.get(path).await.assert_redirect_to(destination);
    }
}

#[laravel::test]
async fn halogen_doctor_passes(app: Application) {
    app.command("halogen:doctor --strict")
        .await
        .assert_successful();
}
