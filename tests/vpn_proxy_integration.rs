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
    assert!(should_bypass_no_proxy(
        "http://[::1]:8080/v1",
        "127.0.0.1,localhost,::1"
    ));
    assert!(should_bypass_no_proxy("http://[::1]:8080/v1", "[::1]"));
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

#[test]
fn account_scoped_errors_skip_shared_vpn_rotation() {
    use app::services::gateway::vpn_rotation::is_account_scoped_error;

    assert!(is_account_scoped_error(
        "codebuddy-intl",
        429,
        r#"{"code":6004,"msg":"usage exceeds frequency limit, will reset at 2026-12-27 14:00:00"}"#
    ));
    assert!(is_account_scoped_error(
        "codebuddy-intl",
        403,
        r#"{"code":11140,"msg":"request illegal","displayMsg":{"en":"Your account has been restricted due to unusual activity"}}"#
    ));
    assert!(is_account_scoped_error(
        "kiro",
        402,
        r#"{"message":"You have reached the limit.","reason":"MONTHLY_REQUEST_COUNT"}"#
    ));
    assert!(is_account_scoped_error(
        "kiro",
        403,
        r#"{"message":"Your User ID is temporarily suspended."}"#
    ));
    assert!(is_account_scoped_error(
        "kiro",
        429,
        r#"{"message":"Too many requests","reason":"USER_REQUEST_RATE_LIMIT"}"#
    ));
    assert!(!is_account_scoped_error(
        "opencode",
        429,
        r#"{"type":"error","error":{"type":"FreeUsageLimitError"}}"#
    ));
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

#[laravel::test]
async fn default_fastvpnrelay_pool_seeded_and_used_by_opencode(_app: Application) {
    use app::services::gateway::proxy::{
        DEFAULT_FASTVPN_RELAY_POOL_ID, DEFAULT_NO_PROXY, DEFAULT_PROXY_URL, DEFAULT_VPN_ROTATE_URL,
        reset_proxy_routing_state, resolve_proxy_for_request,
    };
    use app::services::gateway::vpn_rotation::is_rotatable_pool;
    use app::services::storage::{proxy_pools, settings};

    reset_proxy_routing_state();

    let pool = proxy_pools::get(DEFAULT_FASTVPN_RELAY_POOL_ID)
        .await
        .unwrap()
        .expect("default fastvpnrelay pool should be seeded by migration");
    assert_eq!(pool["proxyUrl"], json!(DEFAULT_PROXY_URL));
    assert_eq!(pool["vpnRotateUrl"], json!(DEFAULT_VPN_ROTATE_URL));
    assert_eq!(pool["noProxy"], json!(DEFAULT_NO_PROXY));
    assert_eq!(pool["isDefault"], json!(true));
    assert_eq!(pool["isActive"], json!(true));

    let resolved = resolve_proxy_for_request(
        "opencode",
        None,
        Some("https://opencode.ai/inference/openai/v1/chat/completions"),
        &[],
    )
    .await
    .expect("opencode should resolve to default fastvpnrelay pool");
    assert_eq!(resolved.pool_id.as_deref(), Some(DEFAULT_FASTVPN_RELAY_POOL_ID));
    assert_eq!(resolved.url, DEFAULT_PROXY_URL);
    assert_eq!(resolved.source, "default_pool");
    assert!(is_rotatable_pool(resolved.pool.as_ref().unwrap()));

    // Loopback targets bypass default proxy.
    assert!(
        resolve_proxy_for_request("ollama", None, Some("http://127.0.0.1:8080/v1"), &[])
            .await
            .is_none()
    );
    assert!(
        resolve_proxy_for_request("ollama", None, Some("http://[::1]:8080/v1"), &[])
            .await
            .is_none()
    );

    // Explicit opt-out disables default proxy fallback.
    settings::write(&json!({ "outboundProxyEnabled": false }))
        .await
        .unwrap();
    assert!(
        resolve_proxy_for_request(
            "opencode",
            None,
            Some("https://opencode.ai/inference/openai/v1/chat/completions"),
            &[]
        )
        .await
        .is_none()
    );
}

#[laravel::test]
async fn legacy_namecheap_pool_and_outbound_setting_migrate_to_fastvpnrelay(_app: Application) {
    use app::services::gateway::proxy::{
        DEFAULT_FASTVPN_RELAY_POOL_ID, DEFAULT_FASTVPN_RELAY_POOL_NAME, DEFAULT_NO_PROXY, DEFAULT_PROXY_URL,
        DEFAULT_VPN_ROTATE_URL, migrate_legacy_namecheap_proxies, reset_proxy_routing_state, resolve_proxy_for_request,
    };
    use app::services::storage::{providers, proxy_pools, settings};

    reset_proxy_routing_state();

    // Remove seeded default pool to simulate an older DB upgraded in place.
    proxy_pools::delete(DEFAULT_FASTVPN_RELAY_POOL_ID).await.unwrap();

    let legacy_id = "legacy-nc-1";
    proxy_pools::create(&json!({
        "id": legacy_id,
        "name": "fastvpn-namecheap",
        "proxyUrl": "http://127.0.0.1:18888",
        "vpnRotateUrl": "http://127.0.0.1:18889/rotate",
        "isActive": false,
    }))
    .await
    .unwrap();

    let conn = providers::create(&json!({
        "provider": "opencode",
        "authType": "apikey",
        "name": "OpenCode Legacy",
        "isActive": true,
        "providerSpecificData": { "proxyPoolId": legacy_id },
    }))
    .await
    .unwrap();

    settings::write(&json!({
        "outboundProxyEnabled": true,
        "outboundProxyUrl": "http://127.0.0.1:18888",
    }))
    .await
    .unwrap();

    let report = migrate_legacy_namecheap_proxies().await.unwrap();
    assert_eq!(report.migrated_pools, 1);
    assert!(report.migrated_outbound_setting);
    assert_eq!(report.default_pool_id.as_deref(), Some(legacy_id));

    let migrated = proxy_pools::get(legacy_id).await.unwrap().unwrap();
    assert_eq!(migrated["name"], json!(DEFAULT_FASTVPN_RELAY_POOL_NAME));
    assert_eq!(migrated["proxyUrl"], json!(DEFAULT_PROXY_URL));
    assert_eq!(migrated["vpnRotateUrl"], json!(DEFAULT_VPN_ROTATE_URL));
    assert_eq!(migrated["noProxy"], json!(DEFAULT_NO_PROXY));
    assert_eq!(migrated["isDefault"], json!(true));
    assert_eq!(migrated["isActive"], json!(true));

    let resolved = resolve_proxy_for_request(
        "opencode",
        Some(&conn),
        Some("https://opencode.ai/inference/openai/v1/chat/completions"),
        &[],
    )
    .await
    .unwrap();
    assert_eq!(resolved.pool_id.as_deref(), Some(legacy_id));
    assert_eq!(resolved.url, DEFAULT_PROXY_URL);

    let updated_settings = settings::read().await.unwrap();
    assert_eq!(updated_settings["outboundProxyUrl"], json!(DEFAULT_PROXY_URL));
    assert_eq!(updated_settings["outboundNoProxy"], json!(DEFAULT_NO_PROXY));
}

#[tokio::test]
async fn vpn_rotation_parses_fastvpnrelay_payload_and_allows_relay_host() {
    use app::services::gateway::vpn_rotation::{reset_vpn_rotation, rotate_vpn_exit_with_cooldown};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = Router::new().route(
        "/api/rotate",
        post(|| async {
            AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "ok": true,
                        "rotated": true,
                        "profile": "NCVPN-CA-Vancouver-TCP.ovpn",
                        "exit_ip": "173.255.171.35",
                        "watchdog": {
                            "profile": "NCVPN-CA-Vancouver-TCP.ovpn",
                            "exit_ip": "173.255.171.35",
                            "rotations": [
                                { "old_ip": "205.185.192.140", "new_ip": "173.255.171.35" }
                            ]
                        }
                    })
                    .to_string(),
                ))
                .unwrap()
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, srv).await;
    });

    let pool = json!({
        "id": "test-fastvpnrelay-payload",
        "name": "fastvpnrelay",
        "vpnRotateUrl": format!("http://{addr}/api/rotate"),
    });
    reset_vpn_rotation(Some("test-fastvpnrelay-payload"));

    let res = rotate_vpn_exit_with_cooldown(&pool, "rate_limit_429", Duration::from_secs(20)).await;
    assert!(res.ok);
    assert_eq!(res.old_ip.as_deref(), Some("205.185.192.140"));
    assert_eq!(res.new_ip.as_deref(), Some("173.255.171.35"));
    assert_eq!(res.profile.as_deref(), Some("NCVPN-CA-Vancouver-TCP.ovpn"));
}

#[tokio::test]
async fn cancelled_rotation_leader_clears_inflight_and_unblocks_next_caller() {
    use app::services::gateway::vpn_rotation::{reset_vpn_rotation, rotate_vpn_exit_with_cooldown};

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = Router::new().route(
        "/api/rotate",
        post(move || {
            let calls_srv = calls_srv.clone();
            async move {
                let n = calls_srv.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Simulate a slow watchdog call so the leader future gets cancelled mid-flight.
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                AxumResponse::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "ok": true,
                            "profile": "NCVPN-SG-Singapore-TCP.ovpn",
                            "exit_ip": "103.209.252.86",
                        })
                        .to_string(),
                    ))
                    .unwrap()
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, srv).await;
    });

    let pool_id = "test-cancelled-leader";
    let pool = json!({
        "id": pool_id,
        "name": "fastvpnrelay",
        "vpnRotateUrl": format!("http://{addr}/api/rotate"),
    });
    reset_vpn_rotation(Some(pool_id));

    // Cancel the leader mid-rotation.
    let timed_out = tokio::time::timeout(
        Duration::from_millis(80),
        rotate_vpn_exit_with_cooldown(&pool, "rate_limit_429", Duration::from_secs(20)),
    )
    .await;
    assert!(timed_out.is_err(), "leader should have been cancelled");

    // The next caller MUST dial fresh and succeed instead of getting stuck with "waiter interrupted".
    let res = rotate_vpn_exit_with_cooldown(&pool, "rate_limit_429", Duration::from_secs(20)).await;
    assert!(res.ok, "expected recovery after cancelled leader, got: {:?}", res.error);
    assert_eq!(res.new_ip.as_deref(), Some("103.209.252.86"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[laravel::test]
async fn no_auth_provider_strategy_overrides_stale_connection_proxy_pool_id(app: Application) {
    use app::services::gateway::proxy::{reset_proxy_routing_state, resolve_proxy_for_request};
    use app::services::storage::{providers, proxy_pools, settings};

    reset_proxy_routing_state();
    let session = login(&app).await;

    proxy_pools::create(&json!({
        "id": "vercel-1",
        "name": "vercel-relay",
        "type": "vercel",
        "proxyUrl": "https://vercel-relay-test.vercel.app",
        "isActive": true,
    }))
    .await
    .unwrap();

    let conn = providers::create(&json!({
        "provider": "opencode",
        "authType": "apikey",
        "name": "OpenCode Stale",
        "proxyPoolId": "fastvpn-relay",
        "providerSpecificData": { "proxyPoolId": "fastvpn-relay" },
        "isActive": true,
    }))
    .await
    .unwrap();
    let conn_id = conn["id"].as_str().unwrap().to_string();

    settings::write(&json!({
        "providerStrategies": {
            "opencode": { "proxyPoolId": "vercel-1" }
        }
    }))
    .await
    .unwrap();

    // Even before the stale connection row is cleaned, providerStrategies must win for noAuth providers.
    let resolved = resolve_proxy_for_request(
        "opencode",
        Some(&conn),
        Some("https://opencode.ai/inference/openai/v1/chat/completions"),
        &[],
    )
    .await
    .unwrap();
    assert_eq!(resolved.pool_id.as_deref(), Some("vercel-1"));

    // Updating providerStrategies via PATCH /api/settings also clears the stale binding on the row.
    app.patch("/api/settings")
        .with_cookies_from(&session)
        .json(json!({
            "providerStrategies": {
                "opencode": { "proxyPoolId": "vercel-1" }
            }
        }))
        .await
        .assert_ok();

    let refreshed = providers::get(&conn_id).await.unwrap().unwrap();
    assert!(refreshed.get("proxyPoolId").is_none_or(Value::is_null));
    assert!(
        refreshed
            .get("providerSpecificData")
            .and_then(|d| d.get("proxyPoolId"))
            .is_none_or(Value::is_null)
    );
}

#[laravel::test]
async fn proxy_combo_crud_validation_resolution_and_smart_rotation_removed(app: Application) {
    use app::services::gateway::proxy::{
        has_alternative_proxy_pool, mark_proxy_unhealthy, reset_proxy_routing_state, resolve_proxy_for_request,
    };
    use app::services::storage::{providers, proxy_pools, settings};
    use std::time::Duration;

    reset_proxy_routing_state();
    let session = login(&app).await;

    for (id, name, port, latency) in [
        ("cmb-a", "Pool A", 18901, 200),
        ("cmb-b", "Pool B", 18902, 50),
        ("cmb-c", "Pool C", 18903, 120),
        ("cmb-other", "Unrelated Pool", 18904, 10),
    ] {
        proxy_pools::create(&json!({
            "id": id,
            "name": name,
            "proxyUrl": format!("http://127.0.0.1:{port}"),
            "lastLatencyMs": latency,
            "isActive": true,
        }))
        .await
        .unwrap();
    }

    // Reject empty poolIds
    app.post("/api/proxy-pools")
        .with_cookies_from(&session)
        .json(json!({ "type": "combo", "name": "empty", "poolIds": [] }))
        .await
        .assert_status(400);

    // Create fallback combo [cmb-a, cmb-b, cmb-c]
    let created = app
        .post("/api/proxy-pools")
        .with_cookies_from(&session)
        .json(json!({
            "type": "combo",
            "name": "opencode-fallback",
            "comboStrategy": "fallback",
            "poolIds": ["cmb-a", "cmb-b", "cmb-c"],
            "isActive": true,
        }))
        .await;
    created.assert_status(201);
    let combo_id = created.json()["proxyPool"]["id"].as_str().unwrap().to_string();

    // Reject nested combo
    app.post("/api/proxy-pools")
        .with_cookies_from(&session)
        .json(json!({
            "type": "combo",
            "name": "nested",
            "poolIds": [combo_id],
        }))
        .await
        .assert_status(400);

    // Reject manual VPN rotate on combo
    app.post(format!("/api/proxy-pools/{combo_id}/rotate"))
        .with_cookies_from(&session)
        .json(json!({ "reason": "manual" }))
        .await
        .assert_status(400);

    // Bind combo to noAuth provider (opencode)
    settings::write(&json!({
        "providerStrategies": {
            "opencode": { "proxyPoolId": combo_id }
        }
    }))
    .await
    .unwrap();

    // Fallback resolves in exact configured order: cmb-a -> cmb-b -> cmb-c
    let r1 = resolve_proxy_for_request("opencode", None, None, &[]).await.unwrap();
    assert_eq!(r1.pool_id.as_deref(), Some("cmb-a"));
    assert_eq!(r1.pool_name.as_deref(), Some("opencode-fallback → Pool A"));
    assert!(has_alternative_proxy_pool("opencode", None, None, &[], "cmb-a").await);

    // Fallback is stateless across requests: even if cmb-a is marked unhealthy,
    // a fresh request (empty excluded_pool_ids) still starts from #1 (cmb-a).
    // Failover only happens within the same request via excluded_pool_ids.
    mark_proxy_unhealthy("opencode", "cmb-a", Duration::from_secs(60));
    let r1_again = resolve_proxy_for_request("opencode", None, None, &[]).await.unwrap();
    assert_eq!(r1_again.pool_id.as_deref(), Some("cmb-a"));

    let r2 = resolve_proxy_for_request("opencode", None, None, &["cmb-a".to_string()])
        .await
        .unwrap();
    assert_eq!(r2.pool_id.as_deref(), Some("cmb-b"));

    let r3 = resolve_proxy_for_request("opencode", None, None, &["cmb-a".to_string(), "cmb-b".to_string()])
        .await
        .unwrap();
    assert_eq!(r3.pool_id.as_deref(), Some("cmb-c"));

    // Round-robin combo cycles strictly within combo members
    reset_proxy_routing_state();
    app.put(format!("/api/proxy-pools/{combo_id}"))
        .with_cookies_from(&session)
        .json(json!({ "comboStrategy": "round-robin" }))
        .await
        .assert_ok();
    let rr1 = resolve_proxy_for_request("opencode", None, None, &[]).await.unwrap();
    let rr2 = resolve_proxy_for_request("opencode", None, None, &[]).await.unwrap();
    let rr3 = resolve_proxy_for_request("opencode", None, None, &[]).await.unwrap();
    assert_eq!(rr1.pool_id.as_deref(), Some("cmb-a"));
    assert_eq!(rr2.pool_id.as_deref(), Some("cmb-b"));
    assert_eq!(rr3.pool_id.as_deref(), Some("cmb-c"));

    // Lowest-latency combo ignores faster unrelated pool (cmb-other = 10ms) and picks cmb-b (50ms)
    reset_proxy_routing_state();
    app.put(format!("/api/proxy-pools/{combo_id}"))
        .with_cookies_from(&session)
        .json(json!({ "comboStrategy": "lowest-latency" }))
        .await
        .assert_ok();
    let ll = resolve_proxy_for_request("opencode", None, None, &[]).await.unwrap();
    assert_eq!(ll.pool_id.as_deref(), Some("cmb-b"));

    // Connection-bound combo resolves through connection_combo
    let conn = providers::create(&json!({
        "provider": "openai",
        "authType": "apikey",
        "name": "OpenAI Combo",
        "providerSpecificData": { "proxyPoolId": combo_id },
        "isActive": true,
    }))
    .await
    .unwrap();
    let cr = resolve_proxy_for_request("openai", Some(&conn), None, &[])
        .await
        .unwrap();
    assert_eq!(cr.pool_id.as_deref(), Some("cmb-b"));
    assert_eq!(cr.source, "connection_combo");

    // Legacy "smart" rotateStrategy is ignored (smart rotation removed)
    settings::write(&json!({
        "outboundProxyEnabled": false,
        "providerStrategies": {
            "anthropic": { "rotateStrategy": "smart" }
        }
    }))
    .await
    .unwrap();
    assert!(resolve_proxy_for_request("anthropic", None, None, &[]).await.is_none());

    // Deleting member pool prunes it from combo's poolIds
    app.delete("/api/proxy-pools/cmb-b")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    let updated_combo = app
        .get(format!("/api/proxy-pools/{combo_id}"))
        .with_cookies_from(&session)
        .await;
    updated_combo.assert_ok();
    assert_eq!(updated_combo.json()["poolIds"], json!(["cmb-a", "cmb-c"]));
}

#[laravel::test]
async fn proxy_combo_fallback_switches_live_on_429_and_transport_error_for_non_opencode(app: Application) {
    use app::services::gateway::proxy::reset_proxy_routing_state;
    use app::services::storage::{api_keys, providers, proxy_pools};

    reset_proxy_routing_state();

    let relay1_hits = Arc::new(AtomicUsize::new(0));
    let relay2_hits = Arc::new(AtomicUsize::new(0));

    let r1_hits = relay1_hits.clone();
    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = l1.local_addr().unwrap();
    let app1 = Router::new().fallback(post(move || {
        let hits = r1_hits.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            AxumResponse::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "error": { "message": "rate limited" } }).to_string(),
                ))
                .unwrap()
        }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(l1, app1).await;
    });

    let r2_hits = relay2_hits.clone();
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = l2.local_addr().unwrap();
    let app2 = Router::new().fallback(post(move || {
        let hits = r2_hits.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "id": "chatcmpl-relay-2",
                        "object": "chat.completion",
                        "model": "gpt-4o-mini",
                        "choices": [{
                            "index": 0,
                            "message": { "role": "assistant", "content": "served-via-relay-2" },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
                    })
                    .to_string(),
                ))
                .unwrap()
        }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(l2, app2).await;
    });

    proxy_pools::create(&json!({
        "id": "live-relay-1",
        "name": "Relay 1",
        "type": "vercel",
        "proxyUrl": format!("http://{addr1}"),
        "noProxy": "",
        "strictProxy": true,
        "isActive": true,
    }))
    .await
    .unwrap();
    proxy_pools::create(&json!({
        "id": "live-relay-2",
        "name": "Relay 2",
        "type": "vercel",
        "proxyUrl": format!("http://{addr2}"),
        "noProxy": "",
        "strictProxy": true,
        "isActive": true,
    }))
    .await
    .unwrap();
    proxy_pools::create(&json!({
        "id": "live-combo-429",
        "name": "OpenAI Fallback Combo",
        "type": "combo",
        "comboStrategy": "fallback",
        "poolIds": ["live-relay-1", "live-relay-2"],
        "isActive": true,
    }))
    .await
    .unwrap();

    providers::create(&json!({
        "provider": "openai",
        "authType": "apikey",
        "name": "OpenAI Live Combo",
        "apiKey": "sk-test",
        "baseUrl": "https://api.openai.com/v1",
        "providerSpecificData": { "proxyPoolId": "live-combo-429" },
        "isActive": true,
    }))
    .await
    .unwrap();

    let key = api_keys::create(&json!({ "name": "combo-fallback-key" }))
        .await
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string();

    // Request 1: hits Relay 1 (429), fails over live to Relay 2 (200 OK) even though strictProxy=true
    let resp1 = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "hi" }] }))
        .await;
    resp1
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("served-via-relay-2"));
    assert_eq!(relay1_hits.load(Ordering::SeqCst), 1);
    assert_eq!(relay2_hits.load(Ordering::SeqCst), 1);

    // Request 2: proxy combo does not remember failed members across requests,
    // so it retries from Relay 1 (429) and fails over live to Relay 2 (200 OK).
    let resp2 = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "hi again" }] }))
        .await;
    resp2
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("served-via-relay-2"));
    assert_eq!(relay1_hits.load(Ordering::SeqCst), 2);
    assert_eq!(relay2_hits.load(Ordering::SeqCst), 2);

    // Transport error failover (code 0): dead relay #1 -> live relay #2
    reset_proxy_routing_state();
    proxy_pools::create(&json!({
        "id": "dead-relay-1",
        "name": "Dead Relay",
        "type": "vercel",
        "proxyUrl": "http://127.0.0.1:1",
        "noProxy": "",
        "strictProxy": true,
        "isActive": true,
    }))
    .await
    .unwrap();
    proxy_pools::update(
        "live-combo-429",
        &json!({ "poolIds": ["dead-relay-1", "live-relay-2"] }),
    )
    .await
    .unwrap();

    let resp3 = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "transport test" }] }))
        .await;
    resp3
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("served-via-relay-2"));
    assert_eq!(relay2_hits.load(Ordering::SeqCst), 3);
}

#[laravel::test]
async fn proxy_combo_exhaustion_does_not_leak_to_unrelated_default_pool(_app: Application) {
    use app::services::gateway::proxy::{
        has_alternative_proxy_pool, reset_proxy_routing_state, resolve_proxy_for_request,
    };
    use app::services::storage::{proxy_pools, settings};

    reset_proxy_routing_state();

    for (id, port) in [("iso-x", 18921), ("iso-y", 18922)] {
        proxy_pools::create(&json!({
            "id": id,
            "name": id,
            "proxyUrl": format!("http://127.0.0.1:{port}"),
            "isActive": true,
        }))
        .await
        .unwrap();
    }
    proxy_pools::create(&json!({
        "id": "iso-combo",
        "name": "Isolated Combo",
        "type": "combo",
        "comboStrategy": "fallback",
        "poolIds": ["iso-x", "iso-y"],
        "isActive": true,
    }))
    .await
    .unwrap();

    settings::write(&json!({
        "providerStrategies": {
            "opencode": { "proxyPoolId": "iso-combo" }
        }
    }))
    .await
    .unwrap();

    assert!(
        has_alternative_proxy_pool("opencode", None, None, &[], "iso-x").await,
        "iso-y should still be available"
    );
    assert!(
        !has_alternative_proxy_pool("opencode", None, None, &["iso-x".to_string()], "iso-y").await,
        "exhausted combo must NOT leak to default fastvpnrelay pool"
    );
    assert!(
        resolve_proxy_for_request("opencode", None, None, &["iso-x".to_string(), "iso-y".to_string()])
            .await
            .is_none(),
        "exhausted combo must return None instead of unrelated default pool"
    );
}
