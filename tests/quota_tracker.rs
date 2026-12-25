use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::get;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

async fn credits_mock() -> AxumResponse {
    let payload = json!({
        "quotas": {
            "credits": {
                "used": 25,
                "total": 100,
                "remainingPercentage": 75,
            }
        }
    });
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn start_credits_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/credits", get(credits_mock));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[laravel::test]
async fn quota_tracker_client_listing_and_usage(app: Application) {
    let session = login(&app).await;
    let mock_base = start_credits_mock().await;

    // Missing connection returns 404
    app.get("/api/usage/nonexistent-id")
        .with_cookies_from(&session)
        .await
        .assert_status(404);

    // Create an OAuth Claude connection (usage-eligible) and a plain OpenAI API key (not usage-eligible)
    let claude = app
        .post("/api/providers")
        .with_cookies_from(&session)
        .json(json!({
            "provider": "claude",
            "authType": "oauth",
            "name": "Claude Main",
            "accessToken": "secret-tok",
            "isActive": true,
            "priority": 1,
        }))
        .await;
    claude.assert_status(201);

    let openai = app
        .post("/api/providers")
        .with_cookies_from(&session)
        .json(json!({
            "provider": "openai",
            "authType": "apikey",
            "name": "OpenAI Key",
            "apiKey": "sk-secret",
            "isActive": true,
        }))
        .await;
    openai.assert_status(201);
    let openai_id = openai.json()["connection"]["id"].as_str().unwrap().to_string();

    // Non-eligible connection returns 200 with explanation message
    app.get(format!("/api/usage/{openai_id}"))
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("message", json!("Usage not available for this provider"));

    // Create compatible node with quotaEnabled=true + connection pointing to mock /credits
    let node_id = "openai-compatible-quota-test";
    app.post("/api/provider-nodes")
        .with_cookies_from(&session)
        .json(json!({
            "id": node_id,
            "name": "Test Quota Node",
            "baseUrl": mock_base,
            "quotaEnabled": true,
            "quotaPath": "/credits",
        }))
        .await
        .assert_status(201);

    let compat = app
        .post("/api/providers")
        .with_cookies_from(&session)
        .json(json!({
            "provider": node_id,
            "authType": "apikey",
            "name": "Compat Node Key",
            "apiKey": "sk-compat",
            "isActive": true,
            "priority": 2,
        }))
        .await;
    compat.assert_status(201);
    let compat_id = compat.json()["connection"]["id"].as_str().unwrap().to_string();

    // Client listing returns only eligible connections, with secrets stripped
    let listing = app
        .get("/api/providers/client?sort=priority")
        .with_cookies_from(&session)
        .await;
    listing.assert_ok();
    let body: Value = listing.json();
    let conns = body["connections"].as_array().unwrap();
    assert_eq!(conns.len(), 2);
    assert_eq!(conns[0]["provider"], json!("claude"));
    assert!(conns[0].get("accessToken").is_none());
    assert_eq!(conns[1]["provider"], json!(node_id));
    assert!(conns[1].get("apiKey").is_none());
    assert_eq!(body["totals"]["eligibleConnections"], json!(2));

    // Real quota fetch against mock /credits endpoint
    app.get(format!("/api/usage/{compat_id}"))
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("quotas.credits.used", json!(25))
        .assert_json_path("quotas.credits.total", json!(100));
}
