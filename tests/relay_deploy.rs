use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response as AxumResponse;
use axum::routing::{get, patch, post};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

fn env_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

#[test]
fn serverless_relay_url_inference_and_request_rewrite() {
    use app::services::gateway::proxy::{ProxyResolution, infer_serverless_relay_type, is_serverless_relay_url};
    use reqwest::header::HeaderMap;

    assert_eq!(
        infer_serverless_relay_type("https://my-relay.vercel.app"),
        Some("vercel")
    );
    assert_eq!(
        infer_serverless_relay_type("https://my-relay.vercel.app/api/relay"),
        Some("vercel")
    );
    assert_eq!(
        infer_serverless_relay_type("https://worker.example.workers.dev"),
        Some("cloudflare")
    );
    assert_eq!(
        infer_serverless_relay_type("https://site.netlify.app/.netlify/functions/relay"),
        Some("netlify")
    );
    assert_eq!(
        infer_serverless_relay_type("https://relay.asepharyana.my.id:18443"),
        None
    );
    assert!(is_serverless_relay_url("https://my-relay.vercel.app"));
    assert!(!is_serverless_relay_url("http://127.0.0.1:8080"));

    let relay = ProxyResolution {
        url: "https://my-relay.vercel.app".to_string(),
        pool_id: Some("p1".to_string()),
        pool_name: Some("vercel-relay".to_string()),
        pool: Some(json!({ "type": "vercel", "relaySecret": "s3cr3t" })),
        strict_proxy: false,
        source: "connection_pool",
    };
    let mut headers = HeaderMap::new();
    let rewritten = relay
        .rewrite_request_for_relay("https://api.openai.com/v1/chat/completions?foo=bar", &mut headers)
        .unwrap();
    assert_eq!(rewritten, "https://my-relay.vercel.app");
    assert_eq!(headers["x-relay-target"], "https://api.openai.com");
    assert_eq!(headers["x-relay-path"], "/v1/chat/completions?foo=bar");
    assert_eq!(headers["x-relay-secret"], "s3cr3t");

    let normal = ProxyResolution {
        url: "http://127.0.0.1:8888".to_string(),
        pool_id: None,
        pool_name: None,
        pool: Some(json!({ "type": "http" })),
        strict_proxy: false,
        source: "connection_pool",
    };
    let mut normal_headers = HeaderMap::new();
    let unchanged = normal
        .rewrite_request_for_relay("https://api.openai.com/v1/models", &mut normal_headers)
        .unwrap();
    assert_eq!(unchanged, "https://api.openai.com/v1/models");
    assert!(normal_headers.get("x-relay-target").is_none());
}

#[tokio::test]
async fn serverless_relay_probe_verifies_egress_and_rejects_leaks_and_auth_errors() {
    use app::services::gateway::proxy::probe_relay_pool;

    let mode = Arc::new(Mutex::new("ok"));
    let mode_srv = mode.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/relay",
        get(move |headers: HeaderMap| {
            let mode_srv = mode_srv.clone();
            async move {
                let current = *mode_srv.lock().unwrap();
                let secret = headers
                    .get("x-relay-secret")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                match current {
                    "unauthorized" => AxumResponse::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .body(Body::from(json!({ "error": "Unauthorized relay request" }).to_string()))
                        .unwrap(),
                    "sso" => AxumResponse::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .header("x-vercel-mitigated", "challenge")
                        .body(Body::from("Vercel Authentication Required"))
                        .unwrap(),
                    "not_found" => AxumResponse::builder()
                        .status(StatusCode::NOT_FOUND)
                        .body(Body::from("NOT_FOUND"))
                        .unwrap(),
                    "leak" => {
                        assert_eq!(secret, "my-secret");
                        AxumResponse::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(Body::from(json!({ "ip": "45.127.35.244" }).to_string()))
                            .unwrap()
                    }
                    _ => {
                        assert_eq!(secret, "my-secret");
                        AxumResponse::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(Body::from(json!({ "ip": "76.76.21.21" }).to_string()))
                            .unwrap()
                    }
                }
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let relay_url = format!("http://{addr}/relay");
    let pool = json!({ "type": "vercel", "relaySecret": "my-secret" });
    let egress_urls = vec!["https://api.ipify.org?format=json".to_string()];

    // Valid masked egress succeeds.
    *mode.lock().unwrap() = "ok";
    let ok = probe_relay_pool(
        &pool,
        &relay_url,
        "https://example.com/",
        Some("45.127.35.244"),
        Some(&egress_urls),
    )
    .await;
    assert!(ok.ok, "expected ok, got: {:?}", ok.error);
    assert_eq!(ok.egress_ip.as_deref(), Some("76.76.21.21"));
    assert_eq!(ok.egress_changed, Some(true));

    // Host IP leak MUST fail.
    *mode.lock().unwrap() = "leak";
    let leak = probe_relay_pool(
        &pool,
        &relay_url,
        "https://example.com/",
        Some("45.127.35.244"),
        Some(&egress_urls),
    )
    .await;
    assert!(!leak.ok, "leaked host IP must fail probe");
    assert_eq!(leak.egress_changed, Some(false));
    assert!(leak.error.as_deref().unwrap_or("").contains("matches host IP"));

    // Unauthorized relay secret MUST fail.
    *mode.lock().unwrap() = "unauthorized";
    let unauth = probe_relay_pool(
        &pool,
        &relay_url,
        "https://example.com/",
        Some("45.127.35.244"),
        Some(&egress_urls),
    )
    .await;
    assert!(!unauth.ok);
    assert!(unauth.error.as_deref().unwrap_or("").contains("x-relay-secret"));

    // Vercel SSO protection MUST fail.
    *mode.lock().unwrap() = "sso";
    let sso = probe_relay_pool(
        &pool,
        &relay_url,
        "https://example.com/",
        Some("45.127.35.244"),
        Some(&egress_urls),
    )
    .await;
    assert!(!sso.ok);
    assert!(sso.error.as_deref().unwrap_or("").contains("Deployment Protection"));

    // 404 broken route MUST fail.
    *mode.lock().unwrap() = "not_found";
    let nf = probe_relay_pool(
        &pool,
        &relay_url,
        "https://example.com/",
        Some("45.127.35.244"),
        Some(&egress_urls),
    )
    .await;
    assert!(!nf.ok);
    assert!(nf.error.as_deref().unwrap_or("").contains("HTTP 404"));
}

#[laravel::test]
async fn vercel_deploy_saves_redacted_key_and_redeploys_on_update(app: Application) {
    let _guard = env_lock().lock().await;
    let session = login(&app).await;

    let deploy_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sso_patched: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    let deploy_bodies_srv = deploy_bodies.clone();
    let sso_patched_srv = sso_patched.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock = Router::new()
        .route(
            "/v13/deployments",
            post(move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let deploy_bodies_srv = deploy_bodies_srv.clone();
                async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    assert_eq!(auth, "Bearer vc-test-token");
                    deploy_bodies_srv.lock().unwrap().push(body);
                    AxumResponse::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "id": "dpl_1",
                                "projectId": "prj_1",
                                "readyState": "BUILDING",
                                "url": "vercel-relay-hash.vercel.app",
                                "alias": ["vercel-relay.vercel.app"],
                            })
                            .to_string(),
                        ))
                        .unwrap()
                }
            }),
        )
        .route(
            "/v9/projects/{id}",
            patch(move |Path(_id): Path<String>, axum::Json(body): axum::Json<Value>| {
                let sso_patched_srv = sso_patched_srv.clone();
                async move {
                    if body.get("ssoProtection") == Some(&Value::Null) {
                        *sso_patched_srv.lock().unwrap() = true;
                    }
                    AxumResponse::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap()
                }
            }),
        )
        .route(
            "/v13/deployments/{id}",
            get(|Path(_id): Path<String>| async {
                AxumResponse::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "readyState": "READY",
                            "url": "vercel-relay-hash.vercel.app",
                            "alias": ["vercel-relay.vercel.app"],
                        })
                        .to_string(),
                    ))
                    .unwrap()
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock).await;
    });

    unsafe {
        std::env::set_var("VERCEL_API_BASE", format!("http://{addr}"));
        std::env::set_var("RELAY_DEPLOY_POLL_MS", "10");
    }

    // 1. Deploy via dashboard-jobs (matches the UI flow).
    let started = app
        .post("/api/dashboard-jobs")
        .with_cookies_from(&session)
        .json(json!({
            "kind": "deploy-relay",
            "title": "Deploying Vercel Relay",
            "payload": {
                "provider": "vercel",
                "form": {
                    "vercelToken": "vc-test-token",
                    "projectName": "vercel-relay",
                    "transport": "wreq",
                }
            }
        }))
        .await;
    started.assert_status(201);
    let job_id = started.json()["jobId"].as_str().unwrap().to_string();
    // Job record must NOT expose the raw token.
    assert!(!started.text().contains("vc-test-token"));

    let mut done = false;
    for _ in 0..80 {
        let status = app
            .get(format!("/api/dashboard-jobs?id={job_id}"))
            .with_cookies_from(&session)
            .await;
        status.assert_ok();
        assert!(!status.text().contains("vc-test-token"));
        if status.json()["job"]["status"] == "done" {
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(done, "deploy-relay dashboard job did not finish");
    assert!(*sso_patched.lock().unwrap(), "expected PATCH ssoProtection: null");

    let first_body = deploy_bodies.lock().unwrap()[0].clone();
    let files = first_body["files"].as_array().unwrap();
    let relay_js = files.iter().find(|f| f["file"] == "api/relay.js").unwrap()["data"]
        .as_str()
        .unwrap();
    assert!(relay_js.contains("wreq-js"));
    assert!(relay_js.contains("x-forwarded-"));
    assert!(relay_js.contains("RELAY_SECRET"));

    // 2. Verify redacted API response exposes safe metadata only.
    let listing = app.get("/api/proxy-pools").with_cookies_from(&session).await;
    listing.assert_ok();
    assert!(!listing.text().contains("vc-test-token"));
    assert!(!listing.text().contains("relayDeployConfig"));
    assert!(!listing.text().contains("relaySecret"));
    let pool = listing.json()["proxyPools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["type"] == "vercel")
        .unwrap()
        .clone();
    let pool_id = pool["id"].as_str().unwrap().to_string();
    assert_eq!(pool["hasDeployToken"], json!(true));
    assert_eq!(pool["canRedeploy"], json!(true));
    assert_eq!(pool["relayUpdateAvailable"], json!(false));
    assert_eq!(pool["relayTransport"], json!("wreq"));

    // 3. Simulate outdated pool -> redeploy-outdated uses saved key without re-entering token.
    app::services::storage::proxy_pools::update(&pool_id, &json!({ "relayCodeVersion": "old-v1" }))
        .await
        .unwrap();
    let outdated_listing = app.get("/api/proxy-pools").with_cookies_from(&session).await;
    let outdated_pool = outdated_listing.json()["proxyPools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == pool_id)
        .unwrap()
        .clone();
    assert_eq!(outdated_pool["relayUpdateAvailable"], json!(true));

    let redeploy_all = app
        .post("/api/proxy-pools/redeploy-outdated")
        .with_cookies_from(&session)
        .await;
    redeploy_all.assert_ok();
    assert_eq!(redeploy_all.json()["attempted"], json!(1));
    assert_eq!(redeploy_all.json()["succeeded"], json!(1));
    assert_eq!(deploy_bodies.lock().unwrap().len(), 2);

    // 4. Updating transport with redeploy: true switches worker to node:https using saved key.
    let updated = app
        .put(format!("/api/proxy-pools/{pool_id}"))
        .with_cookies_from(&session)
        .json(json!({ "relayTransport": "https", "redeploy": true }))
        .await;
    updated.assert_ok();
    assert_eq!(updated.json()["redeployed"], json!(true));
    assert_eq!(updated.json()["relayTransport"], json!("https"));
    assert_eq!(updated.json()["relayUpdateAvailable"], json!(false));
    assert_eq!(deploy_bodies.lock().unwrap().len(), 3);
    let third_relay_js = deploy_bodies.lock().unwrap()[2]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["file"] == "api/relay.js")
        .unwrap()["data"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(third_relay_js.contains("node:https"));
    assert!(!third_relay_js.contains("wreq-js"));

    unsafe {
        std::env::remove_var("VERCEL_API_BASE");
        std::env::remove_var("RELAY_DEPLOY_POLL_MS");
    }
}

#[test]
fn relay_client_rewrites_serverless_relay_requests_and_preserves_custom_headers() {
    use app::services::gateway::proxy::{ProxyResolution, RelayClient};
    use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};

    let relay = ProxyResolution {
        url: "https://my-relay.vercel.app".to_string(),
        pool_id: Some("p1".to_string()),
        pool_name: Some("vercel-relay".to_string()),
        pool: Some(json!({ "type": "vercel", "relaySecret": "s3cr3t" })),
        strict_proxy: false,
        source: "connection_pool",
    };
    let client = RelayClient::new(Some(&relay), None).unwrap();
    let mut custom = HeaderMap::new();
    custom.insert(AUTHORIZATION, HeaderValue::from_static("Bearer test-key"));
    let req = client
        .post("https://api.openai.com/v1/embeddings")
        .headers(custom)
        .build()
        .unwrap();
    assert_eq!(req.url().as_str(), "https://my-relay.vercel.app/");
    assert_eq!(req.headers()["x-relay-target"], "https://api.openai.com");
    assert_eq!(req.headers()["x-relay-path"], "/v1/embeddings");
    assert_eq!(req.headers()["x-relay-secret"], "s3cr3t");
    assert_eq!(req.headers()[AUTHORIZATION], "Bearer test-key");
}

#[laravel::test]
async fn has_alternative_proxy_pool_guards_single_pool_and_allows_multi_pool_failover(_app: Application) {
    use app::services::gateway::proxy::{has_alternative_proxy_pool, reset_proxy_routing_state};
    use app::services::storage::{proxy_pools, settings};

    reset_proxy_routing_state();
    // Ensure only one pool exists (remove any seeded defaults if present)
    for pool in proxy_pools::list().await.unwrap() {
        if let Some(id) = pool.get("id").and_then(Value::as_str) {
            let _ = proxy_pools::delete(id).await;
        }
    }
    proxy_pools::create(&json!({
        "id": "only-pool",
        "name": "only-pool",
        "type": "vercel",
        "proxyUrl": "https://only.vercel.app",
        "isActive": true,
    }))
    .await
    .unwrap();
    settings::write(&json!({
        "outboundProxyEnabled": false,
        "providerStrategies": {
            "opencode": { "rotateStrategy": "smart" }
        }
    }))
    .await
    .unwrap();

    assert!(
        !has_alternative_proxy_pool(
            "opencode",
            None,
            Some("https://opencode.ai/inference/openai/v1/chat/completions"),
            &[],
            "only-pool"
        )
        .await
    );

    proxy_pools::create(&json!({
        "id": "second-pool",
        "name": "second-pool",
        "type": "vercel",
        "proxyUrl": "https://second.vercel.app",
        "isActive": true,
    }))
    .await
    .unwrap();

    assert!(
        has_alternative_proxy_pool(
            "opencode",
            None,
            Some("https://opencode.ai/inference/openai/v1/chat/completions"),
            &[],
            "only-pool"
        )
        .await
    );
}

#[laravel::test]
async fn bulk_create_redacts_and_infers_type_and_bulk_destroy_protects_bound_pools(app: Application) {
    let session = login(&app).await;

    let created = app
        .post("/api/proxy-pools/bulk")
        .with_cookies_from(&session)
        .json(json!({
            "pools": [
                {
                    "id": "bulk-vercel-1",
                    "name": "Bulk Vercel",
                    "proxyUrl": "https://bulk-test.vercel.app",
                    "relaySecret": "top-secret",
                    "relayDeployConfig": { "provider": "vercel", "token": "vc-secret-token" }
                },
                {
                    "id": "bulk-free-1",
                    "name": "Bulk Free",
                    "proxyUrl": "http://127.0.0.1:9999"
                }
            ]
        }))
        .await;
    created.assert_status(201);
    assert!(!created.text().contains("top-secret"));
    assert!(!created.text().contains("vc-secret-token"));
    assert_eq!(created.json()["created"][0]["type"], json!("vercel"));

    // Bind bulk-vercel-1 to a connection so bulk delete protects it.
    let conn = app
        .post("/api/providers")
        .with_cookies_from(&session)
        .json(json!({
            "provider": "openai",
            "authType": "apikey",
            "name": "Bound OpenAI",
            "apiKey": "sk-bound",
            "proxyPoolId": "bulk-vercel-1",
            "isActive": true,
        }))
        .await;
    conn.assert_status(201);

    // Deleting only the bound pool returns 409.
    let blocked = app
        .delete("/api/proxy-pools/bulk")
        .with_cookies_from(&session)
        .json(json!({ "ids": ["bulk-vercel-1"] }))
        .await;
    blocked.assert_status(409);

    // Deleting both skips the bound pool and deletes only the unbound one.
    let partial = app
        .delete("/api/proxy-pools/bulk")
        .with_cookies_from(&session)
        .json(json!({ "ids": ["bulk-vercel-1", "bulk-free-1"] }))
        .await;
    partial.assert_ok();
    assert_eq!(partial.json()["deletedCount"], json!(1));
    assert_eq!(partial.json()["skippedBoundCount"], json!(1));
}

#[laravel::test]
async fn dashboard_health_check_runs_concurrently_and_reports_counts(app: Application) {
    let session = login(&app).await;
    let started = app
        .post("/api/dashboard-jobs")
        .with_cookies_from(&session)
        .json(json!({
            "kind": "health-check",
            "title": "Health check",
            "payload": { "poolIds": ["nonexistent-pool-a", "nonexistent-pool-b"] }
        }))
        .await;
    started.assert_status(201);
    let job_id = started.json()["jobId"].as_str().unwrap().to_string();

    let mut done = false;
    for _ in 0..80 {
        let status = app
            .get(format!("/api/dashboard-jobs?id={job_id}"))
            .with_cookies_from(&session)
            .await;
        status.assert_ok();
        if status.json()["job"]["status"] == "done" {
            assert_eq!(status.json()["job"]["result"]["total"], json!(2));
            assert_eq!(status.json()["job"]["result"]["dead"], json!(2));
            assert_eq!(status.json()["job"]["result"]["alive"], json!(0));
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    assert!(done, "health-check dashboard job did not finish");
}

#[laravel::test]
async fn deleting_pool_clears_dangling_provider_strategy_reference(app: Application) {
    use app::services::storage::{proxy_pools, settings};

    let session = login(&app).await;
    proxy_pools::create(&json!({
        "id": "pool-to-delete",
        "name": "Temp Pool",
        "proxyUrl": "https://temp-pool.vercel.app",
        "type": "vercel",
        "isActive": true,
    }))
    .await
    .unwrap();

    settings::write(&json!({
        "providerStrategies": {
            "opencode": { "proxyPoolId": "pool-to-delete" }
        }
    }))
    .await
    .unwrap();

    app.delete("/api/proxy-pools/pool-to-delete")
        .with_cookies_from(&session)
        .await
        .assert_ok();

    let after = settings::read().await.unwrap();
    let opencode_pid = after
        .pointer("/providerStrategies/opencode/proxyPoolId")
        .and_then(Value::as_str);
    assert_eq!(opencode_pid, None, "dangling proxyPoolId should be cleared on delete");
}
