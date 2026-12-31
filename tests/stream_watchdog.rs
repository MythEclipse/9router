use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::Json as AxumJson;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn start_mock_handler<F, Fut>(handler: F) -> String
where
    F: Fn(Value) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = AxumResponse> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(any(move |AxumJson(body): AxumJson<Value>| {
        let handler = handler.clone();
        async move { handler(body).await }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn sse_chunk(text: &str, finish: Option<&str>) -> String {
    let payload = json!({
        "id": "chatcmpl-watch",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "gpt-4o-mini",
        "choices": [{
            "index": 0,
            "delta": if text.is_empty() { json!({}) } else { json!({ "role": "assistant", "content": text }) },
            "finish_reason": finish,
        }],
    });
    format!("data: {payload}\n\n")
}

fn ok_openai_response(text: &str, stream: bool) -> AxumResponse {
    if stream {
        let body = format!(
            "{}{}data: [DONE]\n\n",
            sse_chunk(text, None),
            sse_chunk("", Some("stop"))
        );
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    } else {
        let payload = json!({
            "id": "chatcmpl-watch",
            "object": "chat.completion",
            "created": 1,
            "model": "gpt-4o-mini",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": text },
                "finish_reason": "stop",
            }],
            "usage": { "prompt_tokens": 5, "completion_tokens": 5, "total_tokens": 10 },
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap()
    }
}

async fn seed_custom_provider(prefix: &str, base_url: &str) {
    app::services::storage::provider_nodes::create(&json!({
        "id": prefix,
        "prefix": prefix,
        "type": "openai-compatible",
        "baseUrl": format!("{base_url}/v1"),
    }))
    .await
    .unwrap();
    app::services::storage::providers::create(&json!({
        "provider": prefix,
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": format!("{base_url}/v1"),
        "priority": 1,
        "isActive": true,
    }))
    .await
    .unwrap();
}

async fn seed_openai(base_url: &str) {
    app::services::storage::providers::create(&json!({
        "provider": "openai",
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": format!("{base_url}/v1"),
        "priority": 1,
        "isActive": true,
    }))
    .await
    .unwrap();
}

async fn seed_key() -> String {
    let record = app::services::storage::api_keys::create(&json!({ "name": "stream-watch-test" }))
        .await
        .expect("seed api key");
    record["key"].as_str().unwrap().to_string()
}

#[laravel::test]
async fn pre_commit_first_chunk_stall_fails_over_to_next_combo_member(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamFirstChunkTimeoutMs": 150,
    }))
    .await
    .unwrap();

    let stall_base = start_mock_handler(|_| async move {
        let stream = futures::stream::pending::<Result<Bytes, std::io::Error>>();
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("first-chunk-recovered", true) }).await;

    seed_custom_provider("stallfirst", &stall_base).await;
    seed_openai(&ok_base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-first-chunk-stall",
        "models": ["stallfirst/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();

    let key = seed_key().await;
    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-first-chunk-stall",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    resp.assert_ok()
        .assert_see("first-chunk-recovered")
        .assert_see("[DONE]");
}

#[laravel::test]
async fn headers_timeout_fails_over_to_next_combo_member(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamHeadersTimeoutMs": 150,
    }))
    .await
    .unwrap();

    let slow_headers_base = start_mock_handler(|_| async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        ok_openai_response("too-late", true)
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("headers-recovered", true) }).await;

    seed_custom_provider("slowhdr", &slow_headers_base).await;
    seed_openai(&ok_base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-headers-timeout",
        "models": ["slowhdr/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();

    let key = seed_key().await;
    let started = std::time::Instant::now();
    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-headers-timeout",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    assert!(started.elapsed() < Duration::from_secs(2));
    resp.assert_ok().assert_see("headers-recovered").assert_see("[DONE]");
}

#[laravel::test]
async fn mid_stream_stall_emits_error_and_records_stalled_status(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 220,
        "streamHeartbeatIntervalMs": 60,
    }))
    .await
    .unwrap();

    let stall_mid_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("partial-", None))), 1)),
                _ => {
                    futures::future::pending::<()>().await;
                    None
                }
            }
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;

    seed_openai(&stall_mid_base).await;
    let key = seed_key().await;

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    let body = resp.text();
    assert!(body.contains("partial-"), "expected partial chunk in: {body}");
    assert!(body.contains(": keepalive"), "expected keepalive in: {body}");
    assert!(
        body.contains("stream_stalled"),
        "expected stream_stalled error in: {body}"
    );
    assert!(!body.contains("[DONE]"), "stalled stream must not emit [DONE]: {body}");

    let error_logs = app::services::storage::observability::list_error_logs(20)
        .await
        .unwrap();
    assert!(
        error_logs
            .iter()
            .any(|e| e.get("errorType").and_then(Value::as_str) == Some("stream_stall")),
        "expected stream_stall error log, got: {error_logs:?}"
    );
}

#[laravel::test]
async fn mid_stream_comment_only_keepalive_spam_triggers_stall_watchdog(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 220,
        "streamHeartbeatIntervalMs": 0,
    }))
    .await
    .unwrap();

    let spam_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            if step == 0 {
                Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("hello-", None))), 1))
            } else {
                tokio::time::sleep(Duration::from_millis(40)).await;
                Some((
                    Ok::<_, std::io::Error>(Bytes::from(": ping\n\n")),
                    step.saturating_add(1),
                ))
            }
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;

    seed_openai(&spam_base).await;
    let key = seed_key().await;

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    let body = resp.text();
    assert!(body.contains("hello-"), "expected initial chunk in: {body}");
    assert!(
        body.contains("stream_stalled"),
        "comment-only keepalives must not reset watchdog: {body}"
    );
    assert!(!body.contains("[DONE]"), "{body}");
}

#[laravel::test]
async fn stream_ends_immediately_on_done_when_upstream_keeps_socket_open(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 5000,
    }))
    .await
    .unwrap();

    let open_after_done_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => {
                    let payload = format!(
                        "{}{}data: [DONE]\n\n",
                        sse_chunk("done-fast", None),
                        sse_chunk("", Some("stop"))
                    );
                    Some((Ok::<_, std::io::Error>(Bytes::from(payload)), 1))
                }
                _ => {
                    futures::future::pending::<()>().await;
                    None
                }
            }
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;

    seed_openai(&open_after_done_base).await;
    let key = seed_key().await;

    let started = std::time::Instant::now();
    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    assert!(started.elapsed() < Duration::from_secs(2));
    resp.assert_ok().assert_see("done-fast").assert_see("[DONE]");
}

#[laravel::test]
async fn stream_finishes_cleanly_after_post_finish_grace_without_done(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 5000,
        "streamPostFinishGraceMs": 120,
    }))
    .await
    .unwrap();

    let no_done_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => {
                    let payload = format!("{}{}", sse_chunk("grace-ok", None), sse_chunk("", Some("stop")));
                    Some((Ok::<_, std::io::Error>(Bytes::from(payload)), 1))
                }
                _ => {
                    futures::future::pending::<()>().await;
                    None
                }
            }
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;

    seed_openai(&no_done_base).await;
    let key = seed_key().await;

    let started = std::time::Instant::now();
    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    assert!(started.elapsed() < Duration::from_secs(2));
    let body = resp.text();
    assert!(body.contains("grace-ok"), "{body}");
    assert!(
        !body.contains("stream_stalled"),
        "post-finish grace should finish cleanly: {body}"
    );
}

#[laravel::test]
async fn mid_stream_stall_formats_error_for_claude_and_responses_clients(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 180,
        "streamHeartbeatIntervalMs": 0,
    }))
    .await
    .unwrap();

    let stall_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("part", None))), 1)),
                _ => {
                    futures::future::pending::<()>().await;
                    None
                }
            }
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;

    seed_openai(&stall_base).await;
    let key = seed_key().await;

    let claude_resp = app
        .post("/api/v1/messages")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    let claude_body = claude_resp.text();
    assert!(claude_body.contains("event: error"), "{claude_body}");
    assert!(claude_body.contains("api_error"), "{claude_body}");
    assert!(!claude_body.contains("event: message_stop"), "{claude_body}");

    let responses_resp = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "input": "hi",
        }))
        .await;
    let responses_body = responses_resp.text();
    assert!(responses_body.contains("response.failed"), "{responses_body}");
    assert!(responses_body.contains("stream_stalled"), "{responses_body}");
    assert!(!responses_body.contains("response.completed"), "{responses_body}");
}

#[laravel::test]
async fn slow_healthy_stream_emits_keepalive_and_succeeds(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 1000,
        "streamHeartbeatIntervalMs": 60,
    }))
    .await
    .unwrap();

    let slow_ok_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("part1-", None))), 1)),
                1 => {
                    tokio::time::sleep(Duration::from_millis(160)).await;
                    let tail = format!("{}data: [DONE]\n\n", sse_chunk("part2", Some("stop")));
                    Some((Ok::<_, std::io::Error>(Bytes::from(tail)), 2))
                }
                _ => None,
            }
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;

    seed_openai(&slow_ok_base).await;
    let key = seed_key().await;

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    let body = resp.text();
    assert!(body.contains("part1-"), "{body}");
    assert!(body.contains(": keepalive"), "{body}");
    assert!(body.contains("part2"), "{body}");
    assert!(body.contains("[DONE]"), "{body}");
    assert!(!body.contains("stream_stalled"), "{body}");
}

#[laravel::test]
async fn non_streaming_body_stall_fails_over_to_next_combo_member(app: Application) {
    app::services::storage::settings::write(&json!({
        "nonStreamBodyTimeoutMs": 150,
    }))
    .await
    .unwrap();

    let hang_body_base = start_mock_handler(|_| async move {
        let stream = futures::stream::pending::<Result<Bytes, std::io::Error>>();
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from_stream(stream))
            .unwrap()
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("body-recovered", false) }).await;

    seed_custom_provider("hangbody", &hang_body_base).await;
    seed_openai(&ok_base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-body-stall",
        "models": ["hangbody/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();

    let key = seed_key().await;
    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-body-stall",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    resp.assert_ok()
        .assert_json_path("choices.0.message.content", json!("body-recovered"));
}
