use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response as AxumResponse;
use axum::routing::{get, post};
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

async fn codebuddy_billing_mock(headers: HeaderMap, body: String) -> AxumResponse {
    assert_eq!(body, "{}");
    assert_eq!(
        headers.get("authorization").and_then(|v| v.to_str().ok()),
        Some("Bearer cb-test-token")
    );
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(
        headers.get("accept").and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(
        headers.get("user-agent").and_then(|v| v.to_str().ok()),
        Some("CLI/2.192.0 CodeBuddy/2.192.0")
    );
    assert_eq!(headers.get("x-product").and_then(|v| v.to_str().ok()), Some("SaaS"));
    let payload = json!({
        "code": 0,
        "data": {
            "Response": {
                "Data": {
                    "Accounts": [
                        {
                            "PackageName": "CodeBuddy Pro",
                            "CycleStartTime": "2026-10-01T00:00:00Z",
                            "CycleEndTime": "2026-11-01T00:00:00Z",
                            "DeductionEndTime": "2027-10-01T00:00:00Z",
                            "CycleCapacityUsed": 10,
                            "CycleCapacityUsedPrecise": "12.5",
                            "CycleCapacitySize": 500,
                            "CycleCapacitySizePrecise": "500.0"
                        },
                        {
                            "PackageName": "CodeBuddy Pro",
                            "CycleStartTime": "2026-10-20T00:00:00Z",
                            "CycleEndTime": "2026-10-27T00:00:00Z",
                            "DeductionEndTime": "2027-10-01T00:00:00Z",
                            "CycleCapacityUsed": 1,
                            "CycleCapacityUsedPrecise": "2.25",
                            "CycleCapacitySize": 100,
                            "CycleCapacitySizePrecise": "100.0"
                        },
                        {
                            "PackageName": "CodeBuddy Extra",
                            "CycleStartTime": "2026-10-05T00:00:00Z",
                            "CycleEndTime": "2026-11-05T00:00:00Z",
                            "DeductionEndTime": "2027-11-05T00:00:00Z",
                            "CycleCapacityUsed": 3,
                            "CycleCapacityUsedPrecise": "3.75",
                            "CycleCapacitySize": 200,
                            "CycleCapacitySizePrecise": "200.0"
                        },
                        {
                            "PackageName": "Bonus Later",
                            "CycleStartTime": "2026-10-01T00:00:00Z",
                            "CycleEndTime": "2026-12-15T00:00:00Z",
                            "DeductionEndTime": "2026-12-15T00:00:00Z",
                            "CapacityUsed": 5,
                            "CapacityUsedPrecise": "6.5",
                            "CapacitySize": 50,
                            "CapacitySizePrecise": "50.0"
                        },
                        {
                            "PackageName": "Bonus Soon",
                            "CycleStartTime": "2026-10-01T00:00:00Z",
                            "CycleEndTime": "2026-10-25T00:00:00Z",
                            "DeductionEndTime": "2026-10-25T00:00:00Z",
                            "CapacityUsed": 1,
                            "CapacityUsedPrecise": "1.25",
                            "CapacitySize": 25,
                            "CapacitySizePrecise": "25.0"
                        }
                    ]
                }
            }
        }
    });
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn codebuddy_intl_billing_mock(headers: HeaderMap, body: String) -> AxumResponse {
    assert_eq!(
        headers.get("x-domain").and_then(|v| v.to_str().ok()),
        Some("www.codebuddy.ai")
    );
    codebuddy_billing_mock(headers, body).await
}

async fn codebuddy_403_mock() -> AxumResponse {
    AxumResponse::builder()
        .status(StatusCode::FORBIDDEN)
        .body(Body::from("{}"))
        .unwrap()
}

async fn start_codebuddy_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/cn/v2/billing/meter/get-user-resource", post(codebuddy_billing_mock))
        .route(
            "/intl/v2/billing/meter/get-user-resource",
            post(codebuddy_intl_billing_mock),
        )
        .route("/403", post(codebuddy_403_mock));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn codebuddy_quota_parses_refill_and_bonus_packs_in_order() {
    use app::services::quota::providers_ext::{fetch_codebuddy_from_url, parse_codebuddy_usage_response};

    let base = start_codebuddy_mock().await;
    let client = app::services::gateway::proxy::RelayClient::default();
    let conn = json!({ "accessToken": "cb-test-token" });

    for (provider, path) in [
        ("codebuddy-cn", "/cn/v2/billing/meter/get-user-resource"),
        ("codebuddy-intl", "/intl/v2/billing/meter/get-user-resource"),
    ] {
        let url = format!("{base}{path}");
        let (status, body) = fetch_codebuddy_from_url(&client, provider, &url, &conn).await.unwrap();
        assert_eq!(status, 200);
        assert_eq!(body["plan"], json!("CodeBuddy Pro"));

        let quotas = body["quotas"].as_object().unwrap();
        let keys: Vec<&str> = quotas.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec!["Weekly", "Monthly", "Monthly 2", "Bonus Pack 1", "Bonus Pack 2"]
        );

        assert_eq!(quotas["Weekly"]["used"], json!(2.25));
        assert_eq!(quotas["Weekly"]["total"], json!(100.0));
        assert_eq!(quotas["Weekly"]["recurring"], json!(true));
        assert_eq!(quotas["Weekly"]["unlimited"], json!(false));

        assert_eq!(quotas["Monthly"]["used"], json!(12.5));
        assert_eq!(quotas["Monthly"]["total"], json!(500.0));
        assert_eq!(quotas["Monthly"]["recurring"], json!(true));

        assert_eq!(quotas["Monthly 2"]["used"], json!(3.75));
        assert_eq!(quotas["Monthly 2"]["total"], json!(200.0));
        assert_eq!(quotas["Monthly 2"]["recurring"], json!(true));

        assert_eq!(quotas["Bonus Pack 1"]["used"], json!(1.25));
        assert_eq!(quotas["Bonus Pack 1"]["total"], json!(25.0));
        assert_eq!(quotas["Bonus Pack 1"]["recurring"], json!(false));
        assert_eq!(quotas["Bonus Pack 1"]["unlimited"], json!(false));

        assert_eq!(quotas["Bonus Pack 2"]["used"], json!(6.5));
        assert_eq!(quotas["Bonus Pack 2"]["total"], json!(50.0));
        assert_eq!(quotas["Bonus Pack 2"]["recurring"], json!(false));
    }

    // 403 maps to 401 so quota/mod.rs triggers OAuth force-refresh + retry
    let (status, _) = fetch_codebuddy_from_url(&client, "codebuddy-cn", &format!("{base}/403"), &conn)
        .await
        .unwrap();
    assert_eq!(status, 401);

    // Non-zero code and empty Accounts return descriptive message
    let err_msg = parse_codebuddy_usage_response("codebuddy-cn", &json!({ "code": 11001, "msg": "bad token" }));
    assert!(err_msg["message"].as_str().unwrap().contains("bad token"));

    let empty = parse_codebuddy_usage_response(
        "codebuddy-intl",
        &json!({ "code": 0, "data": { "Response": { "Data": { "Accounts": [] } } } }),
    );
    assert!(empty["message"].as_str().unwrap().contains("No credit package found"));
}
