use laravel::testing::prelude::*;

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

#[laravel::test]
async fn health_and_version_are_public(app: Application) {
    app.get("/api/health")
        .await
        .assert_ok()
        .assert_json(json!({ "ok": true }));
    app.get("/api/init").await.assert_ok();
    app.get("/api/auth/status")
        .await
        .assert_ok()
        .assert_json(json!({ "authenticated": false, "role": null, "keyId": null, "requireLogin": true }));
}

#[laravel::test]
async fn dashboard_routes_require_a_session(app: Application) {
    app.get("/api/settings")
        .await
        .assert_unauthorized()
        .assert_header("x-auth-redirect", "/dashboard/login");
    app.get("/api/keys")
        .await
        .assert_unauthorized()
        .assert_header("x-auth-redirect", "/dashboard/login");
    app.post("/api/auth/login")
        .json(json!({ "password": "wrong-password" }))
        .await
        .assert_unauthorized()
        .assert_header_missing("x-auth-redirect");
}

#[laravel::test]
async fn login_grants_dashboard_access_and_settings_merge(app: Application) -> laravel::Result<()> {
    let response = login(&app).await;

    app.get("/api/settings").with_cookies_from(&response).await.assert_ok();

    app.patch("/api/settings")
        .with_cookies_from(&response)
        .json(json!({ "siteName": "9router", "password": "secret-hash" }))
        .await
        .assert_ok()
        .assert_json(json!({ "siteName": "9router" }));

    app.get("/api/settings")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_json(json!({ "siteName": "9router" }));

    app.post("/api/auth/logout")
        .with_cookies_from(&response)
        .await
        .assert_ok();
    Ok(())
}

#[laravel::test]
async fn api_keys_crud_and_bulk(app: Application) {
    let response = login(&app).await;
    let created = app
        .post("/api/keys")
        .with_cookies_from(&response)
        .json(json!({
            "name": "CI",
            "allowedModels": "openai/*",
            "allowedEndpoints": ["/v1/chat/completions"]
        }))
        .await;
    created.assert_created().assert_json_path("name", json!("CI"));
    created.assert_json_path("allowedEndpoints.0", json!("/v1/chat/completions"));
    let body: serde_json::Value = created.json();
    let id = body["id"].as_str().expect("id").to_string();
    assert!(body["key"].as_str().unwrap_or("").starts_with("sk-"));

    app.get(format!("/api/keys/{id}"))
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_json_path("id", json!(id));

    app.patch(format!("/api/keys/{id}"))
        .with_cookies_from(&response)
        .json(json!({ "isActive": false, "allowedEndpoints": ["/v1/models"] }))
        .await
        .assert_ok()
        .assert_json_path("isActive", json!(false));

    app.patch("/api/keys/bulk")
        .with_cookies_from(&response)
        .json(json!({
            "ids": [id.clone(), "missing-key"],
            "patch": { "allowedEndpoints": ["/v1/chat/completions"] }
        }))
        .await
        .assert_ok()
        .assert_json_path("updated", json!(1))
        .assert_json_path("missing.0", json!("missing-key"));

    app.get(format!("/api/keys/{id}"))
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_json_path("allowedEndpoints.0", json!("/v1/chat/completions"));

    app.delete(format!("/api/keys/{id}"))
        .with_cookies_from(&response)
        .await
        .assert_ok();
    app.get(format!("/api/keys/{id}"))
        .with_cookies_from(&response)
        .await
        .assert_not_found();
}

#[laravel::test]
async fn combos_and_provider_connections_crud(app: Application) {
    let response = login(&app).await;
    let combo = app
        .post("/api/combos")
        .with_cookies_from(&response)
        .json(json!({ "name": "fast", "models": ["openai/gpt-4o-mini"] }))
        .await;
    combo.assert_created().assert_json_path("name", json!("fast"));
    let combo_id = combo.json()["id"].as_str().expect("combo id").to_string();

    app.get("/api/combos")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_json_path("combos.0.name", json!("fast"));

    app.put(format!("/api/combos/{combo_id}"))
        .with_cookies_from(&response)
        .json(json!({ "name": "fast-updated", "models": ["openai/gpt-4o-mini", "kr/qwen3-coder-next"] }))
        .await
        .assert_ok()
        .assert_json_path("name", json!("fast-updated"))
        .assert_json_path("models.1", json!("kr/qwen3-coder-next"));

    app.get("/api/proxy-pools/import-jobs")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_json_path("jobs", json!([]));

    app.delete("/api/proxy-pools/bulk")
        .with_cookies_from(&response)
        .json(json!({ "ids": [] }))
        .await
        .assert_status(400);

    app.post(format!("/api/combos/{combo_id}/duplicate"))
        .with_cookies_from(&response)
        .await
        .assert_created();

    app.delete(format!("/api/combos/{combo_id}"))
        .with_cookies_from(&response)
        .await
        .assert_ok();

    let connection = app
        .post("/api/providers")
        .with_cookies_from(&response)
        .json(json!({ "provider": "openai", "authType": "apikey", "apiKey": "sk-test-secret" }))
        .await;
    connection.assert_created();
    let connection_body: serde_json::Value = connection.json();
    assert!(connection_body["connection"].get("apiKey").is_none());
    let connection_id = connection_body["connection"]["id"]
        .as_str()
        .expect("connection id")
        .to_string();

    app.get("/api/providers").with_cookies_from(&response).await.assert_ok();

    app.delete(format!("/api/providers/{connection_id}"))
        .with_cookies_from(&response)
        .await
        .assert_ok();
}
