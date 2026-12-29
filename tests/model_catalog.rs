use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use app::services::gateway::model_catalog::{derive_models_url, fetch_suggested_url, parse_models_payload};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use laravel::Application;
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn mock_models(State(state): State<(Arc<AtomicUsize>, Arc<AtomicUsize>)>) -> (StatusCode, Json<Value>) {
    let (hits, fail_flag) = state;
    hits.fetch_add(1, Ordering::SeqCst);
    if fail_flag.load(Ordering::SeqCst) > 0 {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "rate limited" })),
        );
    }
    (
        StatusCode::OK,
        Json(json!({
            "data": [
                {
                    "id": "upstage/solar-mini-4-5:free",
                    "name": "Upstage: Solar Mini 4.5 (free)",
                    "context_length": 524288,
                    "top_provider": { "max_completion_tokens": 131072 },
                    "pricing": { "prompt": "0", "completion": "0" },
                    "architecture": { "output_modalities": ["text"] }
                },
                {
                    "id": "paid/model",
                    "name": "Paid Model",
                    "pricing": { "prompt": "0.001", "completion": "0.002" },
                    "architecture": { "output_modalities": ["text"] }
                },
                {
                    "id": "free/image-only:free",
                    "name": "Free Image",
                    "pricing": { "prompt": "0", "completion": "0" },
                    "architecture": { "output_modalities": ["image"] }
                }
            ]
        })),
    )
}

#[test]
fn derive_and_parse_cover_common_provider_shapes() {
    let entry = json!({
        "id": "example",
        "transport": { "baseUrl": "https://api.example.com/v1/chat/completions" }
    });
    assert_eq!(
        derive_models_url(Some(&entry), None),
        Some(("https://api.example.com/v1/models".to_string(), "openai".to_string(), true))
    );

    let mf_entry = json!({
        "id": "nous",
        "modelsFetcher": { "url": "https://inference-api.nousresearch.com/v1/models", "type": "nous-free" }
    });
    assert_eq!(
        derive_models_url(Some(&mf_entry), None),
        Some((
            "https://inference-api.nousresearch.com/v1/models".to_string(),
            "nous-free".to_string(),
            false
        ))
    );

    let payload = json!({
        "data": [
            {
                "id": "free-text:free",
                "pricing": { "prompt": "0", "completion": "0" },
                "architecture": { "output_modalities": ["text"] }
            },
            {
                "id": "free-image:free",
                "pricing": { "prompt": "0", "completion": "0" },
                "architecture": { "output_modalities": ["image"] }
            },
            {
                "id": "paid-text",
                "pricing": { "prompt": "0.1", "completion": "0.2" },
                "architecture": { "output_modalities": ["text"] }
            }
        ]
    });

    assert_eq!(parse_models_payload(&payload, "openai").len(), 3);
    assert_eq!(parse_models_payload(&payload, "openrouter-free").len(), 2);
    let nous = parse_models_payload(&payload, "nous-free");
    assert_eq!(nous.len(), 1);
    assert_eq!(nous[0]["id"], "free-text:free");
}

#[laravel::test]
async fn fetch_suggested_url_caches_and_serves_stale_on_error(_app: Application) {
    let hits = Arc::new(AtomicUsize::new(0));
    let fail = Arc::new(AtomicUsize::new(0));
    let router = Router::new()
        .route("/v1/models", get(mock_models))
        .with_state((hits.clone(), fail.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let url = format!("http://127.0.0.1:{}/v1/models", addr.port());

    let first = fetch_suggested_url(&url, "nous-free", false).await;
    assert_eq!(first.source, "live");
    assert!(!first.cached);
    assert_eq!(first.models.len(), 1);
    assert_eq!(first.models[0]["id"], "upstage/solar-mini-4-5:free");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Second call hits cache without touching upstream.
    let second = fetch_suggested_url(&url, "nous-free", false).await;
    assert_eq!(second.source, "cache");
    assert!(second.cached);
    assert!(!second.stale);
    assert_eq!(second.models.len(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Force refresh while upstream returns 429 → serves stale cached models.
    fail.store(1, Ordering::SeqCst);
    let third = fetch_suggested_url(&url, "nous-free", true).await;
    assert_eq!(third.source, "stale");
    assert!(third.stale);
    assert_eq!(third.models.len(), 1);
    assert!(third.error.is_some());
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[laravel::test]
async fn fetch_suggested_url_sends_user_agent_header(_app: Application) {
    let router = Router::new().route(
        "/v1/models",
        get(|headers: axum::http::HeaderMap| async move {
            let has_ua = headers
                .get(axum::http::header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|s| !s.trim().is_empty());
            if !has_ua {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "error": "missing user-agent" })),
                );
            }
            (
                StatusCode::OK,
                Json(json!({
                    "data": [{
                        "id": "upstage/solar-mini-4-5:free",
                        "name": "Solar Mini",
                        "architecture": { "output_modalities": ["text"] },
                        "pricing": { "prompt": "0", "completion": "0" }
                    }]
                })),
            )
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let url = format!("http://127.0.0.1:{}/v1/models", addr.port());
    let res = fetch_suggested_url(&url, "nous-free", true).await;
    assert_eq!(res.source, "live", "error: {:?}", res.error);
    assert_eq!(res.models.len(), 1);
}
