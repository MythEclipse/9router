use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::{get, post};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

async fn start_rotate_mock(calls: Arc<AtomicUsize>, ok: bool) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/rotate",
        post(move || {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(80)).await;
                if ok {
                    AxumResponse::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "ok": true,
                                "old_ip": "103.209.252.86",
                                "new_ip": "36.255.206.88",
                                "profile": "SG-Singapore-01.ovpn",
                            })
                            .to_string(),
                        ))
                        .unwrap()
                } else {
                    AxumResponse::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(Body::from(json!({ "ok": false, "error": "watchdog down" }).to_string()))
                        .unwrap()
                }
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/rotate")
}

async fn start_target_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/ok", get(|| async { (StatusCode::OK, "ok") }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/ok")
}

#[test]
fn proxy_helpers_parse_egress_ip_and_no_proxy_and_redact_credentials() {
    use app::services::gateway::proxy::{egress_ip_from, is_ip_address, redact_proxy_url, should_bypass_no_proxy};

    assert_eq!(
        egress_ip_from(r#"{"origin": "36.255.206.88, 10.0.0.1"}"#).as_deref(),
        Some("36.255.206.88")
    );
    assert_eq!(
        egress_ip_from(r#"{"ip": "[2001:db8::1]"}"#).as_deref(),
        Some("2001:db8::1")
    );
    assert_eq!(egress_ip_from("<html>captive portal</html>"), None);
    assert!(is_ip_address("103.209.252.86"));
    assert!(!is_ip_address("not-an-ip"));

    assert!(should_bypass_no_proxy(
        "http://127.0.0.1:8080/v1",
        "localhost,127.0.0.1"
    ));
    assert!(should_bypass_no_proxy("https://api.internal/v1", ".internal"));
    assert!(!should_bypass_no_proxy(
        "https://api.openai.com/v1",
        "localhost,.internal"
    ));

    assert_eq!(
        redact_proxy_url("http://user:secret@127.0.0.1:18888"),
        "http://127.0.0.1:18888/"
    );
}

#[test]
fn should_rotate_proxy_matches_upstream_rules() {
    use app::services::gateway::vpn_rotation::should_rotate_proxy;

    assert!(should_rotate_proxy(0, "connection reset"));
    assert!(should_rotate_proxy(401, ""));
    assert!(should_rotate_proxy(402, ""));
    assert!(should_rotate_proxy(403, ""));
    assert!(should_rotate_proxy(429, ""));
    assert!(should_rotate_proxy(502, ""));
    assert!(should_rotate_proxy(503, ""));
    assert!(should_rotate_proxy(504, ""));
    assert!(should_rotate_proxy(200, "FreeUsageLimitError"));
    assert!(!should_rotate_proxy(400, "invalid model"));
    assert!(!should_rotate_proxy(404, "not found"));
    assert!(!should_rotate_proxy(422, "unprocessable"));
}

#[tokio::test]
async fn vpn_rotation_dedupes_inflight_applies_cooldown_and_fails_open() {
    use app::services::gateway::vpn_rotation::{reset_vpn_rotation, rotate_vpn_exit_with_cooldown};

    let calls = Arc::new(AtomicUsize::new(0));
    let url = start_rotate_mock(calls.clone(), true).await;
    let pool = json!({
        "id": "test-fastvpn-dedup",
        "name": "fastvpn-namecheap",
        "vpnRotateUrl": url,
    });
    reset_vpn_rotation(Some("test-fastvpn-dedup"));

    let mut handles = Vec::new();
    for _ in 0..4 {
        let p = pool.clone();
        handles.push(tokio::spawn(async move {
            rotate_vpn_exit_with_cooldown(&p, "rate_limit_429", Duration::from_secs(20)).await
        }));
    }
    for h in handles {
        let res = h.await.unwrap();
        assert!(res.ok);
        assert_eq!(res.new_ip.as_deref(), Some("36.255.206.88"));
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "concurrent callers must share one dial"
    );

    let cooled = rotate_vpn_exit_with_cooldown(&pool, "rate_limit_429", Duration::from_secs(20)).await;
    assert!(cooled.ok);
    assert!(cooled.from_cooldown);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "cooldown must not trigger a second dial"
    );

    let fail_calls = Arc::new(AtomicUsize::new(0));
    let fail_url = start_rotate_mock(fail_calls, false).await;
    let fail_pool = json!({
        "id": "test-fastvpn-fail",
        "vpnRotateUrl": fail_url,
    });
    reset_vpn_rotation(Some("test-fastvpn-fail"));
    let failed = rotate_vpn_exit_with_cooldown(&fail_pool, "rate_limit_429", Duration::from_secs(20)).await;
    assert!(!failed.ok);
}

#[laravel::test]
async fn fastvpn_pool_binding_rotate_endpoint_and_logs(app: Application) {
    use app::services::console_log;
    use app::services::gateway::vpn_rotation::reset_vpn_rotation;

    let session = login(&app).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let rotate_url = start_rotate_mock(calls.clone(), true).await;
    let _target_url = start_target_mock().await;

    let pool_id = "fastvpn-namecheap-sg";
    reset_vpn_rotation(Some(pool_id));

    let created_pool = app
        .post("/api/proxy-pools")
        .with_cookies_from(&session)
        .json(json!({
            "id": pool_id,
            "name": "fastvpn-namecheap",
            "proxyUrl": "http://127.0.0.1:18888",
            "noProxy": "",
            "type": "http",
            "strictProxy": false,
            "vpnRotateUrl": rotate_url,
            "isActive": true,
        }))
        .await;
    created_pool.assert_status(201);

    // Create provider connection and bind via PUT /api/providers/{id} with proxyPoolId
    let conn = app
        .post("/api/providers")
        .with_cookies_from(&session)
        .json(json!({
            "provider": "openai",
            "authType": "apikey",
            "name": "OpenAI FastVPN",
            "apiKey": "sk-test",
            "isActive": true,
        }))
        .await;
    conn.assert_status(201);
    let conn_id = conn.json()["connection"]["id"].as_str().unwrap().to_string();

    app.put(format!("/api/providers/{conn_id}"))
        .with_cookies_from(&session)
        .json(json!({ "proxyPoolId": pool_id }))
        .await
        .assert_ok()
        .assert_json_path("providerSpecificData.proxyPoolId", json!(pool_id));

    // Listing reports boundConnectionCount == 1
    let listing = app
        .get("/api/proxy-pools?isActive=true&includeUsage=true")
        .with_cookies_from(&session)
        .await;
    listing.assert_ok();
    let pools = listing.json()["proxyPools"].as_array().cloned().unwrap();
    let found = pools.iter().find(|p| p["id"] == pool_id).expect("fastvpn pool in list");
    assert_eq!(found["boundConnectionCount"], json!(1));

    // Deleting a bound pool returns 409 without ?force=true
    app.delete(format!("/api/proxy-pools/{pool_id}"))
        .with_cookies_from(&session)
        .await
        .assert_status(409);

    // Rotate endpoint invokes mock watchdog and emits [PROXY] VPN ROTATE log line
    let rotated = app
        .post(format!("/api/proxy-pools/{pool_id}/rotate"))
        .with_cookies_from(&session)
        .json(json!({ "reason": "manual" }))
        .await;
    rotated.assert_ok();
    let rbody: Value = rotated.json();
    assert_eq!(rbody["ok"], json!(true));
    assert_eq!(rbody["oldIp"], json!("103.209.252.86"));
    assert_eq!(rbody["newIp"], json!("36.255.206.88"));
    assert_eq!(rbody["profile"], json!("SG-Singapore-01.ovpn"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let logs = console_log::snapshot();
    assert!(
        logs.iter().any(|l| l.contains("[PROXY] VPN ROTATE fastvpn-namecheap")),
        "expected VPN ROTATE console log, got: {logs:?}"
    );
}

#[test]
fn region_proximity_and_latency_ranking_prefer_nearest_and_fastest() {
    use app::services::gateway::proxy::{
        rank_pools_by_latency, record_proxy_latency, region_proximity_rank, reset_proxy_routing_state,
    };

    reset_proxy_routing_state();

    assert_eq!(region_proximity_rank(&json!({ "name": "SG-Singapore-01" })), 0);
    assert_eq!(region_proximity_rank(&json!({ "name": "ID-Jakarta" })), 0);
    assert_eq!(region_proximity_rank(&json!({ "name": "JP-Tokyo" })), 2);
    assert_eq!(region_proximity_rank(&json!({ "name": "US-NewYork" })), 3);
    // Generic "id" inside an id field must NOT be treated as Indonesia.
    assert_eq!(
        region_proximity_rank(&json!({ "id": "pool-id-1", "name": "generic" })),
        3
    );

    // Unmeasured pools rank by nearest region first.
    let mut unmeasured = vec![
        json!({ "id": "us-1", "name": "US-NewYork" }),
        json!({ "id": "jp-1", "name": "JP-Tokyo" }),
        json!({ "id": "sg-1", "name": "SG-Singapore" }),
    ];
    rank_pools_by_latency(&mut unmeasured);
    assert_eq!(unmeasured[0]["id"], json!("sg-1"));
    assert_eq!(unmeasured[1]["id"], json!("jp-1"));
    assert_eq!(unmeasured[2]["id"], json!("us-1"));

    // Measured lowest ping wins over slower or unmeasured pools.
    let mut measured = vec![
        json!({ "id": "sg-slow", "name": "SG-Singapore", "lastLatencyMs": 220 }),
        json!({ "id": "jp-fast", "name": "JP-Tokyo", "lastLatencyMs": 45 }),
        json!({ "id": "my-none", "name": "MY-Kuala" }),
    ];
    rank_pools_by_latency(&mut measured);
    assert_eq!(measured[0]["id"], json!("jp-fast"));
    assert_eq!(measured[1]["id"], json!("sg-slow"));
    assert_eq!(measured[2]["id"], json!("my-none"));

    // Live EWMA overrides persisted latency.
    record_proxy_latency("sg-slow", 20);
    rank_pools_by_latency(&mut measured);
    assert_eq!(measured[0]["id"], json!("sg-slow"));
}

#[laravel::test]
async fn lowest_latency_strategy_selects_fastest_and_fails_over(_app: Application) {
    use app::services::gateway::proxy::{mark_proxy_unhealthy, reset_proxy_routing_state, resolve_proxy_for_request};
    use app::services::storage::{proxy_pools, settings};
    use std::time::Duration;

    reset_proxy_routing_state();
    settings::write(&json!({
        "providerStrategies": {
            "openai": { "rotateStrategy": "lowest-latency" }
        }
    }))
    .await
    .unwrap();

    proxy_pools::create(&json!({
        "id": "lat-us",
        "name": "US-West",
        "proxyUrl": "http://127.0.0.1:18881",
        "lastLatencyMs": 250,
        "isActive": true,
    }))
    .await
    .unwrap();
    proxy_pools::create(&json!({
        "id": "lat-sg",
        "name": "SG-Singapore",
        "proxyUrl": "http://127.0.0.1:18882",
        "lastLatencyMs": 35,
        "isActive": true,
    }))
    .await
    .unwrap();
    proxy_pools::create(&json!({
        "id": "lat-jp",
        "name": "JP-Tokyo",
        "proxyUrl": "http://127.0.0.1:18883",
        "lastLatencyMs": 80,
        "isActive": true,
    }))
    .await
    .unwrap();

    let first = resolve_proxy_for_request("openai", None, None, &[]).await.unwrap();
    assert_eq!(first.pool_id.as_deref(), Some("lat-sg"));

    // Mark fastest pool unhealthy -> falls back to next lowest latency (lat-jp).
    mark_proxy_unhealthy("openai", "lat-sg", Duration::from_secs(60));
    let second = resolve_proxy_for_request("openai", None, None, &[]).await.unwrap();
    assert_eq!(second.pool_id.as_deref(), Some("lat-jp"));
}
