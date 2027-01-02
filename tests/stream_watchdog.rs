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

fn reasoning_sse_chunk(text: &str) -> String {
    let payload = json!({
        "id": "chatcmpl-think",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "gpt-4o-mini",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "reasoning_content": text },
            "finish_reason": null,
        }],
    });
    format!("data: {payload}\n\n")
}

fn tool_call_sse_chunk(index: usize, id: Option<&str>, name: Option<&str>, args: &str) -> String {
    let mut function = json!({ "arguments": args });
    if let Some(n) = name {
        function["name"] = json!(n);
    }
    let mut tc = json!({
        "index": index,
        "type": "function",
        "function": function,
    });
    if let Some(i) = id {
        tc["id"] = json!(i);
    }
    let payload = json!({
        "id": "chatcmpl-tool",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "gpt-4o-mini",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "tool_calls": [tc] },
            "finish_reason": null,
        }],
    });
    format!("data: {payload}\n\n")
}

async fn seed_provider_with_base(provider: &str, base_url: &str) {
    app::services::storage::providers::create(&json!({
        "provider": provider,
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": base_url,
        "priority": 1,
        "isActive": true,
    }))
    .await
    .unwrap();
}

async fn seed_responses_provider(prefix: &str, base_url: &str) {
    app::services::storage::provider_nodes::create(&json!({
        "id": prefix,
        "prefix": prefix,
        "type": "openai-compatible",
        "apiType": "responses",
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

#[laravel::test]
async fn clean_early_eof_without_finish_reason_or_done_emits_error_and_records_truncated_status(app: Application) {
    let early_eof_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            let chunk = |reasoning: &str| {
                let payload = json!({
                    "id": "chatcmpl-trunc",
                    "object": "chat.completion.chunk",
                    "created": 1,
                    "model": "gpt-4o-mini",
                    "choices": [{
                        "index": 0,
                        "delta": { "role": "assistant", "reasoning_content": reasoning },
                        "finish_reason": null,
                    }],
                });
                format!("data: {payload}\n\n")
            };
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(chunk("thinking part 1 "))), 1)),
                1 => Some((Ok::<_, std::io::Error>(Bytes::from(chunk("thinking part 2"))), 2)),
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

    seed_openai(&early_eof_base).await;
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
    assert!(body.contains("thinking part 1 "), "{body}");
    assert!(body.contains("thinking part 2"), "{body}");
    assert!(
        body.contains("stream_truncated"),
        "expected stream_truncated error in: {body}"
    );
    assert!(body.contains("\"error\""), "expected error payload in: {body}");
    assert!(
        !body.contains("data: [DONE]"),
        "truncated stream must not emit data: [DONE]: {body}"
    );

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .any(|d| d.get("status").and_then(Value::as_str) == Some("truncated")),
        "expected truncated status in requestDetails, got: {details:?}"
    );

    let error_logs = app::services::storage::observability::list_error_logs(20)
        .await
        .unwrap();
    assert!(
        error_logs.iter().any(|e| {
            e.get("errorType").and_then(Value::as_str) == Some("stream_truncated")
                && e.get("statusCode").and_then(Value::as_i64) == Some(502)
        }),
        "expected stream_truncated (502) error log, got: {error_logs:?}"
    );
}

#[laravel::test]
async fn clean_early_eof_formats_error_for_claude_and_responses_clients(app: Application) {
    let early_eof_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("part", None))), 1)),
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

    seed_openai(&early_eof_base).await;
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
    assert!(responses_body.contains("stream_truncated"), "{responses_body}");
    assert!(!responses_body.contains("response.completed"), "{responses_body}");
}

#[laravel::test]
async fn clean_eof_after_finish_reason_without_done_still_succeeds(app: Application) {
    let finish_no_done_base = start_mock_handler(|_| async move {
        let body = format!("{}{}", sse_chunk("ok-answer", None), sse_chunk("", Some("stop")));
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_openai(&finish_no_done_base).await;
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
    assert!(body.contains("ok-answer"), "{body}");
    assert!(body.contains("[DONE]"), "{body}");
    assert!(!body.contains("stream_truncated"), "{body}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .any(|d| d.get("status").and_then(Value::as_str) == Some("success")),
        "expected success status in requestDetails, got: {details:?}"
    );
}

#[laravel::test]
async fn clean_early_eof_matrix_across_all_four_clients_from_openai_upstream(app: Application) {
    let base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("partial-all", None))), 1)),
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

    seed_openai(&base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-trunc-all",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    let openai_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .text();
    assert!(openai_body.contains("partial-all"), "{openai_body}");
    assert!(openai_body.contains("stream_truncated"), "{openai_body}");
    assert!(openai_body.contains("server_error"), "{openai_body}");
    assert!(!openai_body.contains("data: [DONE]"), "{openai_body}");

    let claude_body = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .text();
    assert!(claude_body.contains("content_block_delta"), "{claude_body}");
    assert!(claude_body.contains("partial-all"), "{claude_body}");
    assert!(claude_body.contains("event: error"), "{claude_body}");
    assert!(claude_body.contains("api_error"), "{claude_body}");
    assert!(!claude_body.contains("event: message_stop"), "{claude_body}");

    let responses_body = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "input": "hi",
        }))
        .await
        .text();
    assert!(
        responses_body.contains("response.output_text.delta"),
        "{responses_body}"
    );
    assert!(responses_body.contains("partial-all"), "{responses_body}");
    assert!(responses_body.contains("response.failed"), "{responses_body}");
    assert!(responses_body.contains("stream_truncated"), "{responses_body}");
    assert!(!responses_body.contains("response.completed"), "{responses_body}");

    let gemini_body = app
        .post("/api/v1beta/models/combo-trunc-all:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
        }))
        .await
        .text();
    assert!(gemini_body.contains("partial-all"), "{gemini_body}");
    assert!(gemini_body.contains("\"error\""), "{gemini_body}");
    assert!(gemini_body.contains("502"), "{gemini_body}");
    assert!(gemini_body.contains("INTERNAL"), "{gemini_body}");
    assert!(!gemini_body.contains("finishReason"), "{gemini_body}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    for client in ["openai", "claude", "responses", "gemini"] {
        assert!(
            details.iter().any(|d| {
                d.get("client").and_then(Value::as_str) == Some(client)
                    && d.get("status").and_then(Value::as_str) == Some("truncated")
            }),
            "expected truncated requestDetails for client={client}, got: {details:?}"
        );
    }

    let error_logs = app::services::storage::observability::list_error_logs(20)
        .await
        .unwrap();
    let trunc_errors = error_logs
        .iter()
        .filter(|e| {
            e.get("errorType").and_then(Value::as_str) == Some("stream_truncated")
                && e.get("statusCode").and_then(Value::as_i64) == Some(502)
        })
        .count();
    assert!(
        trunc_errors >= 4,
        "expected >= 4 stream_truncated (502) error logs, got {trunc_errors}: {error_logs:?}"
    );
}

#[laravel::test]
async fn clean_early_eof_reasoning_only_single_chunk_across_all_clients(app: Application) {
    let base = start_mock_handler(|_| async move {
        let body = reasoning_sse_chunk("deep thinking only");
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_openai(&base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-think-eof",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    let openai_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "think about this" }],
        }))
        .await
        .text();
    assert!(openai_body.contains("deep thinking only"), "{openai_body}");
    assert!(openai_body.contains("stream_truncated"), "{openai_body}");
    assert!(!openai_body.contains("data: [DONE]"), "{openai_body}");

    let claude_body = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "think about this" }],
        }))
        .await
        .text();
    assert!(claude_body.contains("event: error"), "{claude_body}");
    assert!(claude_body.contains("api_error"), "{claude_body}");
    assert!(!claude_body.contains("event: message_stop"), "{claude_body}");

    let responses_body = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "input": "think about this",
        }))
        .await
        .text();
    assert!(responses_body.contains("response.failed"), "{responses_body}");
    assert!(responses_body.contains("stream_truncated"), "{responses_body}");
    assert!(!responses_body.contains("response.completed"), "{responses_body}");

    let gemini_body = app
        .post("/api/v1beta/models/combo-think-eof:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "think about this" }] }],
        }))
        .await
        .text();
    assert!(gemini_body.contains("\"error\""), "{gemini_body}");
    assert!(gemini_body.contains("INTERNAL"), "{gemini_body}");
    assert!(!gemini_body.contains("finishReason"), "{gemini_body}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details.iter().any(|d| {
            d.get("status").and_then(Value::as_str) == Some("truncated")
                && d.get("promptTokens").and_then(Value::as_i64).unwrap_or(0) > 0
                && d.get("completionTokens").and_then(Value::as_i64).unwrap_or(0) > 0
        }),
        "expected truncated requestDetails with estimated promptTokens > 0 and completionTokens > 0, got: {details:?}"
    );
}

#[laravel::test]
async fn clean_early_eof_mid_tool_call_across_openai_claude_and_responses_clients(app: Application) {
    let base = start_mock_handler(|_| async move {
        let body = tool_call_sse_chunk(0, Some("call_trunc_1"), Some("read_file"), "{\"path\":\"/etc/");
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_openai(&base).await;
    let key = seed_key().await;

    let openai_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "read file" }],
        }))
        .await
        .text();
    assert!(openai_body.contains("read_file"), "{openai_body}");
    assert!(openai_body.contains("stream_truncated"), "{openai_body}");
    assert!(!openai_body.contains("data: [DONE]"), "{openai_body}");

    let claude_body = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "read file" }],
        }))
        .await
        .text();
    assert!(claude_body.contains("tool_use"), "{claude_body}");
    assert!(claude_body.contains("input_json_delta"), "{claude_body}");
    assert!(claude_body.contains("event: error"), "{claude_body}");
    assert!(!claude_body.contains("event: message_stop"), "{claude_body}");

    let responses_body = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "input": "read file",
        }))
        .await
        .text();
    assert!(
        responses_body.contains("response.output_item.added"),
        "{responses_body}"
    );
    assert!(
        responses_body.contains("response.function_call_arguments.delta"),
        "{responses_body}"
    );
    assert!(responses_body.contains("response.failed"), "{responses_body}");
    assert!(
        !responses_body.contains("response.output_item.done"),
        "{responses_body}"
    );
    assert!(!responses_body.contains("response.completed"), "{responses_body}");
}

#[laravel::test]
async fn clean_early_eof_from_claude_upstream_and_healthy_claude_without_message_stop(app: Application) {
    let base = start_mock_handler(|req: Value| async move {
        let healthy = req.to_string().contains("healthy");
        let text = if healthy { "claude-ok" } else { "claude-part" };
        let mut body = format!(
            "event: message_start\ndata: {}\n\nevent: content_block_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\n",
            json!({
                "type": "message_start",
                "message": {
                    "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-sonnet-4",
                    "content": [], "stop_reason": null, "stop_sequence": null,
                    "usage": { "input_tokens": 3, "output_tokens": 0 }
                }
            }),
            json!({
                "type": "content_block_start", "index": 0,
                "content_block": { "type": "text", "text": "" }
            }),
            json!({
                "type": "content_block_delta", "index": 0,
                "delta": { "type": "text_delta", "text": text }
            }),
        );
        if healthy {
            body.push_str(&format!(
                "event: message_delta\ndata: {}\n\n",
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                    "usage": { "output_tokens": 2 }
                })
            ));
        }
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_provider_with_base("claude", &base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-claude-stream",
        "models": ["claude/claude-sonnet-4"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    // Truncated mode across all 4 clients.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_trunc = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "stream": true,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(oa_trunc.contains("claude-part"), "{oa_trunc}");
    assert!(oa_trunc.contains("stream_truncated"), "{oa_trunc}");
    assert!(!oa_trunc.contains("data: [DONE]"), "{oa_trunc}");

    let cl_trunc = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(cl_trunc.contains("claude-part"), "{cl_trunc}");
    assert!(cl_trunc.contains("event: error"), "{cl_trunc}");
    assert!(!cl_trunc.contains("event: message_stop"), "{cl_trunc}");

    let rs_trunc = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "stream": true,
            "input": "cut",
        }))
        .await
        .text();
    assert!(rs_trunc.contains("claude-part"), "{rs_trunc}");
    assert!(rs_trunc.contains("response.failed"), "{rs_trunc}");
    assert!(!rs_trunc.contains("response.completed"), "{rs_trunc}");

    let gm_trunc = app
        .post("/api/v1beta/models/combo-claude-stream:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "cut" }] }],
        }))
        .await
        .text();
    assert!(gm_trunc.contains("claude-part"), "{gm_trunc}");
    assert!(gm_trunc.contains("\"error\""), "{gm_trunc}");
    assert!(!gm_trunc.contains("finishReason"), "{gm_trunc}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("truncated")),
        "expected all Claude truncated details to have status=truncated, got: {details:?}"
    );
    for client in ["claude", "gemini"] {
        assert!(
            details.iter().any(|d| {
                d.get("client").and_then(Value::as_str) == Some(client)
                    && d.get("completionTokens").and_then(Value::as_i64).unwrap_or(0) > 0
            }),
            "expected completionTokens > 0 for Claude truncated client={client}, got: {details:?}"
        );
    }

    // Healthy Claude without message_stop (has message_delta stop_reason).
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_ok = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "stream": true,
            "messages": [{ "role": "user", "content": "healthy" }],
        }))
        .await
        .text();
    assert!(oa_ok.contains("claude-ok"), "{oa_ok}");
    assert!(oa_ok.contains("\"finish_reason\":\"stop\""), "{oa_ok}");
    assert!(oa_ok.contains("data: [DONE]"), "{oa_ok}");
    assert!(!oa_ok.contains("stream_truncated"), "{oa_ok}");

    let cl_ok = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "healthy" }],
        }))
        .await
        .text();
    assert!(cl_ok.contains("claude-ok"), "{cl_ok}");
    assert_eq!(cl_ok.matches("event: message_start").count(), 1, "{cl_ok}");
    assert_eq!(cl_ok.matches("event: message_delta").count(), 1, "{cl_ok}");
    assert_eq!(cl_ok.matches("event: message_stop").count(), 1, "{cl_ok}");

    let gm_ok = app
        .post("/api/v1beta/models/combo-claude-stream:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "healthy" }] }],
        }))
        .await
        .text();
    assert!(gm_ok.contains("claude-ok"), "{gm_ok}");
    assert!(gm_ok.contains("STOP"), "{gm_ok}");
    assert!(!gm_ok.contains("\"error\""), "{gm_ok}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("success")),
        "expected healthy Claude details to have status=success, got: {details:?}"
    );
}

#[laravel::test]
async fn clean_early_eof_from_gemini_upstream_and_healthy_gemini_eof(app: Application) {
    let base = start_mock_handler(|req: Value| async move {
        let healthy = req.to_string().contains("healthy");
        let payload = if healthy {
            json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "gem-ok" }] },
                    "finishReason": "STOP"
                }]
            })
        } else {
            json!({
                "candidates": [{
                    "content": { "role": "model", "parts": [{ "text": "gem-part" }] }
                }]
            })
        };
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(format!("data: {payload}\n\n")))
            .unwrap()
    })
    .await;

    seed_provider_with_base("gemini", &format!("{base}/v1beta/models")).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-gem-stream",
        "models": ["gemini/gemini-2.0-flash"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    // Truncated mode across all 4 clients.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_trunc = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "gemini/gemini-2.0-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(oa_trunc.contains("gem-part"), "{oa_trunc}");
    assert!(oa_trunc.contains("stream_truncated"), "{oa_trunc}");
    assert!(!oa_trunc.contains("data: [DONE]"), "{oa_trunc}");

    let cl_trunc = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "gemini/gemini-2.0-flash",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(cl_trunc.contains("gem-part"), "{cl_trunc}");
    assert!(cl_trunc.contains("event: error"), "{cl_trunc}");
    assert!(!cl_trunc.contains("event: message_stop"), "{cl_trunc}");

    let rs_trunc = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "gemini/gemini-2.0-flash",
            "stream": true,
            "input": "cut",
        }))
        .await
        .text();
    assert!(rs_trunc.contains("gem-part"), "{rs_trunc}");
    assert!(rs_trunc.contains("response.failed"), "{rs_trunc}");
    assert!(!rs_trunc.contains("response.completed"), "{rs_trunc}");

    let gm_trunc = app
        .post("/api/v1beta/models/combo-gem-stream:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "cut" }] }],
        }))
        .await
        .text();
    assert!(gm_trunc.contains("gem-part"), "{gm_trunc}");
    assert!(gm_trunc.contains("\"error\""), "{gm_trunc}");
    assert!(!gm_trunc.contains("finishReason"), "{gm_trunc}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("truncated")),
        "expected all Gemini truncated details to have status=truncated, got: {details:?}"
    );

    // Healthy Gemini EOF (no [DONE], has finishReason: STOP).
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_ok = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "gemini/gemini-2.0-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "healthy" }],
        }))
        .await
        .text();
    assert!(oa_ok.contains("gem-ok"), "{oa_ok}");
    assert!(oa_ok.contains("\"finish_reason\":\"stop\""), "{oa_ok}");
    assert!(oa_ok.contains("data: [DONE]"), "{oa_ok}");
    assert!(!oa_ok.contains("stream_truncated"), "{oa_ok}");

    let gm_ok = app
        .post("/api/v1beta/models/combo-gem-stream:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "healthy" }] }],
        }))
        .await
        .text();
    assert!(gm_ok.contains("gem-ok"), "{gm_ok}");
    assert!(gm_ok.contains("STOP"), "{gm_ok}");
    assert!(!gm_ok.contains("\"error\""), "{gm_ok}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("success")),
        "expected healthy Gemini details to have status=success, got: {details:?}"
    );
}

#[laravel::test]
async fn clean_early_eof_from_responses_and_ollama_upstreams(app: Application) {
    let resp_base = start_mock_handler(|req: Value| async move {
        let healthy = req.to_string().contains("healthy");
        let mut body = format!(
            "data: {}\n\ndata: {}\n\n",
            json!({ "type": "response.created", "response": { "id": "resp_1", "status": "in_progress" } }),
            json!({ "type": "response.output_text.delta", "delta": "resp-part" }),
        );
        if healthy {
            body.push_str(&format!(
                "data: {}\n\n",
                json!({
                    "type": "response.completed",
                    "response": { "id": "resp_1", "status": "completed", "usage": { "input_tokens": 4, "output_tokens": 3 } }
                })
            ));
        }
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    let ollama_base = start_mock_handler(|req: Value| async move {
        let healthy = req.to_string().contains("healthy");
        let mut body = format!(
            "{}\n",
            json!({ "message": { "role": "assistant", "content": "oll-part" }, "done": false })
        );
        if healthy {
            body.push_str(&format!(
                "{}\n",
                json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "prompt_eval_count": 5,
                    "eval_count": 3
                })
            ));
        }
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/x-ndjson")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_responses_provider("respup", &resp_base).await;
    seed_provider_with_base("ollama", &ollama_base).await;
    let key = seed_key().await;

    // Responses upstream truncated -> OpenAI + Responses clients.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_r_trunc = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "respup/m1",
            "stream": true,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(oa_r_trunc.contains("resp-part"), "{oa_r_trunc}");
    assert!(oa_r_trunc.contains("stream_truncated"), "{oa_r_trunc}");
    assert!(!oa_r_trunc.contains("data: [DONE]"), "{oa_r_trunc}");

    let rs_r_trunc = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "respup/m1",
            "stream": true,
            "input": "cut",
        }))
        .await
        .text();
    assert!(rs_r_trunc.contains("resp-part"), "{rs_r_trunc}");
    assert!(rs_r_trunc.contains("response.failed"), "{rs_r_trunc}");
    assert!(!rs_r_trunc.contains("response.completed"), "{rs_r_trunc}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("truncated")),
        "expected truncated status for Responses upstream, got: {details:?}"
    );

    // Responses upstream healthy -> OpenAI + Responses clients.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_r_ok = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "respup/m1",
            "stream": true,
            "messages": [{ "role": "user", "content": "healthy" }],
        }))
        .await
        .text();
    assert!(oa_r_ok.contains("resp-part"), "{oa_r_ok}");
    assert!(oa_r_ok.contains("data: [DONE]"), "{oa_r_ok}");
    assert!(!oa_r_ok.contains("stream_truncated"), "{oa_r_ok}");

    let rs_r_ok = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "respup/m1",
            "stream": true,
            "input": "healthy",
        }))
        .await
        .text();
    assert!(rs_r_ok.contains("response.completed"), "{rs_r_ok}");
    assert!(!rs_r_ok.contains("stream_truncated"), "{rs_r_ok}");

    // Ollama NDJSON truncated -> OpenAI client.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let ol_trunc = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "ollama/llama3",
            "stream": true,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(ol_trunc.contains("oll-part"), "{ol_trunc}");
    assert!(ol_trunc.contains("stream_truncated"), "{ol_trunc}");
    assert!(!ol_trunc.contains("data: [DONE]"), "{ol_trunc}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("truncated")),
        "expected truncated status for Ollama upstream, got: {details:?}"
    );

    // Ollama NDJSON healthy -> OpenAI client.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let ol_ok = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "ollama/llama3",
            "stream": true,
            "messages": [{ "role": "user", "content": "healthy" }],
        }))
        .await
        .text();
    assert!(ol_ok.contains("oll-part"), "{ol_ok}");
    assert!(ol_ok.contains("data: [DONE]"), "{ol_ok}");
    assert!(!ol_ok.contains("stream_truncated"), "{ol_ok}");

    let details = app::services::storage::observability::list_request_details(20)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("success")),
        "expected success status for Ollama upstream, got: {details:?}"
    );
}

#[laravel::test]
async fn sse_buffer_edge_cases_trailing_line_without_newline_and_keepalives_before_eof(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 5000,
        "streamHeartbeatIntervalMs": 0,
    }))
    .await
    .unwrap();

    let base = start_mock_handler(|req: Value| async move {
        let prompt = req.to_string();
        if prompt.contains("keepalive-then-eof") {
            let stream = futures::stream::unfold(0u8, |step| async move {
                match step {
                    0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("alive-", None))), 1)),
                    1 | 2 => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        Some((Ok::<_, std::io::Error>(Bytes::from(": ping\n\n")), step + 1))
                    }
                    _ => None,
                }
            });
            return AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap();
        }
        let body = if prompt.contains("done-no-nl") {
            format!("{}data: [DONE]", sse_chunk("ok-done", None))
        } else if prompt.contains("finish-no-nl") {
            format!(
                "{}data: {{\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4o-mini\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}",
                sse_chunk("ok-fin", None)
            )
        } else if prompt.contains("mid-json-cut") {
            format!(
                "{}data: {{\"choices\":[{{\"delta\":{{\"content\":\"cut",
                sse_chunk("prefix-", None)
            )
        } else if prompt.contains("trailing-error-no-nl") {
            format!(
                "{}data: {{\"error\":{{\"message\":\"upstream overloaded\"}}}}",
                sse_chunk("before-err-", None)
            )
        } else {
            sse_chunk("unexpected", Some("stop"))
        };
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_openai(&base).await;
    let key = seed_key().await;

    let send = |text: &str| {
        let key = key.clone();
        let text = text.to_string();
        let app = app.clone();
        async move {
            app.post("/api/v1/chat/completions")
                .header("authorization", format!("Bearer {key}"))
                .json(json!({
                    "model": "openai/gpt-4o-mini",
                    "stream": true,
                    "messages": [{ "role": "user", "content": text }],
                }))
                .await
                .text()
        }
    };

    // done-no-nl
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let b = send("done-no-nl").await;
    assert!(b.contains("data: [DONE]"), "{b}");
    assert!(!b.contains("stream_truncated"), "{b}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("success")
    );

    // finish-no-nl
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let b = send("finish-no-nl").await;
    assert!(b.contains("data: [DONE]"), "{b}");
    assert!(!b.contains("stream_truncated"), "{b}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("success")
    );

    // mid-json-cut
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let b = send("mid-json-cut").await;
    assert!(b.contains("stream_truncated"), "{b}");
    assert!(!b.contains("data: [DONE]"), "{b}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("truncated")
    );

    // keepalive-then-eof
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let b = send("keepalive-then-eof").await;
    assert!(b.contains("alive-"), "{b}");
    assert!(b.contains("stream_truncated"), "{b}");
    assert!(!b.contains("stream_stalled"), "{b}");
    assert!(!b.contains("data: [DONE]"), "{b}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("truncated")
    );

    // trailing-error-no-nl: sent in a single first chunk, so pre-commit peek catches it cleanly.
    let b = send("trailing-error-no-nl").await;
    assert!(b.contains("upstream overloaded"), "{b}");
    assert!(b.contains("rate_limit_error"), "{b}");
    assert!(!b.contains("stream_truncated"), "{b}");
    assert!(!b.contains("data: [DONE]"), "{b}");
}

#[laravel::test]
async fn opencode_cli_transparent_passthrough_early_eof_and_finish_without_done(app: Application) {
    let base = start_mock_handler(|req: Value| async move {
        let healthy = req.to_string().contains("healthy");
        let body = if healthy {
            format!("{}{}", sse_chunk("oc-ok", None), sse_chunk("", Some("stop")))
        } else {
            sse_chunk("oc-part", None)
        };
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_provider_with_base("opencode-go", &format!("{base}/v1")).await;
    let key = seed_key().await;

    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let trunc_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .header("user-agent", "opencode/latest/2.7.0/cli")
        .json(json!({
            "model": "opencode-go/glm-5",
            "stream": true,
            "messages": [{ "role": "user", "content": "cut" }],
        }))
        .await
        .text();
    assert!(trunc_body.contains("oc-part"), "{trunc_body}");
    assert!(trunc_body.contains("stream_truncated"), "{trunc_body}");
    assert!(!trunc_body.contains("data: [DONE]"), "{trunc_body}");
    let oc_details = app::services::storage::observability::list_request_details(5)
        .await
        .unwrap();
    assert_eq!(oc_details[0]["status"], json!("truncated"));
    assert!(
        oc_details[0]["completionTokens"].as_i64().unwrap_or(0) > 0,
        "expected completionTokens > 0 for truncated opencode passthrough, got: {oc_details:?}"
    );

    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let ok_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .header("user-agent", "opencode/latest/2.7.0/cli")
        .json(json!({
            "model": "opencode-go/glm-5",
            "stream": true,
            "messages": [{ "role": "user", "content": "healthy" }],
        }))
        .await
        .text();
    assert!(ok_body.contains("oc-ok"), "{ok_body}");
    assert!(!ok_body.contains("stream_truncated"), "{ok_body}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("success")
    );
}

#[laravel::test]
async fn mid_stream_transport_error_combo_eof_and_non_sse_json_stream_edge_cases(app: Application) {
    let reset_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((Ok::<_, std::io::Error>(Bytes::from(sse_chunk("before-reset", None))), 1)),
                1 => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionReset,
                            "connection reset",
                        )),
                        2,
                    ))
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

    let zero_eof_base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::empty())
            .unwrap()
    })
    .await;

    let think_eof_base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(reasoning_sse_chunk("committed-thinking")))
            .unwrap()
    })
    .await;

    let ok_json_or_sse_base = start_mock_handler(|req: Value| async move {
        let prompt = req.to_string();
        if prompt.contains("valid-json") {
            return ok_openai_response("json-ok", false);
        }
        if prompt.contains("cut-json") {
            return AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from("{\"choices\":[{\"message\":{\"content\":\"cut"))
                .unwrap();
        }
        ok_openai_response("fallback-ok", true)
    })
    .await;

    seed_custom_provider("resetup", &reset_base).await;
    seed_custom_provider("zeroeof", &zero_eof_base).await;
    seed_custom_provider("thinkeof", &think_eof_base).await;
    seed_openai(&ok_json_or_sse_base).await;

    app::services::storage::combos::create(&json!({
        "name": "combo-zero-eof",
        "models": ["zeroeof/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    app::services::storage::combos::create(&json!({
        "name": "combo-think-committed",
        "models": ["thinkeof/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();

    let key = seed_key().await;

    // 1. Mid-stream transport error -> OpenAI + Claude.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let oa_reset = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "resetup/m1",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .text();
    assert!(oa_reset.contains("before-reset"), "{oa_reset}");
    assert!(oa_reset.contains("stream_error"), "{oa_reset}");
    assert!(!oa_reset.contains("stream_truncated"), "{oa_reset}");
    assert!(!oa_reset.contains("data: [DONE]"), "{oa_reset}");

    let cl_reset = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "resetup/m1",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .text();
    assert!(cl_reset.contains("event: error"), "{cl_reset}");
    assert!(!cl_reset.contains("event: message_stop"), "{cl_reset}");

    let details = app::services::storage::observability::list_request_details(10)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .all(|d| d.get("status").and_then(Value::as_str) == Some("error")),
        "expected error status for transport reset, got: {details:?}"
    );
    let errs = app::services::storage::observability::list_error_logs(20)
        .await
        .unwrap();
    assert!(
        errs.iter()
            .any(|e| e.get("errorType").and_then(Value::as_str) == Some("stream_error")),
        "expected stream_error log, got: {errs:?}"
    );

    // 2. Combo pre-commit 0-byte EOF fails over to healthy member.
    let zero_resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-zero-eof",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    zero_resp
        .assert_ok()
        .assert_see("fallback-ok")
        .assert_see("data: [DONE]");

    // 3. Combo post-commit reasoning EOF emits stream_truncated without failover.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let think_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-think-committed",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .text();
    assert!(think_body.contains("committed-thinking"), "{think_body}");
    assert!(think_body.contains("stream_truncated"), "{think_body}");
    assert!(!think_body.contains("fallback-ok"), "{think_body}");
    assert!(!think_body.contains("data: [DONE]"), "{think_body}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("truncated")
    );

    // 4. Non-SSE application/json returned to stream: true.
    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let valid_json_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "valid-json" }],
        }))
        .await
        .text();
    assert!(valid_json_body.contains("json-ok"), "{valid_json_body}");
    assert!(!valid_json_body.contains("stream_truncated"), "{valid_json_body}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("success")
    );

    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let cut_json_body = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "messages": [{ "role": "user", "content": "cut-json" }],
        }))
        .await
        .text();
    assert!(cut_json_body.contains("stream_truncated"), "{cut_json_body}");
    assert!(!cut_json_body.contains("data: [DONE]"), "{cut_json_body}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("truncated")
    );
}

#[laravel::test]
async fn mid_stream_stall_formats_error_for_gemini_client(app: Application) {
    app::services::storage::settings::write(&json!({
        "streamStallTimeoutMs": 180,
        "streamHeartbeatIntervalMs": 0,
    }))
    .await
    .unwrap();

    let stall_base = start_mock_handler(|_| async move {
        let stream = futures::stream::unfold(0u8, |step| async move {
            match step {
                0 => Some((
                    Ok::<_, std::io::Error>(Bytes::from(sse_chunk("gem-stall-part", None))),
                    1,
                )),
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
    app::services::storage::combos::create(&json!({
        "name": "combo-gem-stall",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    let body = app
        .post("/api/v1beta/models/combo-gem-stall:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
        }))
        .await
        .text();
    assert!(body.contains("gem-stall-part"), "{body}");
    assert!(body.contains("DEADLINE_EXCEEDED"), "{body}");
    assert!(body.contains("504"), "{body}");
    assert!(!body.contains("finishReason"), "{body}");

    let details = app::services::storage::observability::list_request_details(5)
        .await
        .unwrap();
    assert!(
        details
            .iter()
            .any(|d| d.get("status").and_then(Value::as_str) == Some("stalled")),
        "expected stalled status in requestDetails, got: {details:?}"
    );
}

#[laravel::test]
async fn non_streaming_sse_early_eof_fails_over_to_next_combo_member(app: Application) {
    let trunc_base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(reasoning_sse_chunk("thinking only no finish")))
            .unwrap()
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("nonstream-sse-recovered", false) }).await;

    seed_custom_provider("truncsse", &trunc_base).await;
    seed_openai(&ok_base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-nonstream-trunc-sse",
        "models": ["truncsse/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-nonstream-trunc-sse",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("nonstream-sse-recovered"));

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "truncsse/m1",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_status(502);
}

#[laravel::test]
async fn pre_commit_data_error_without_newline_fails_over_to_next_combo_member(app: Application) {
    let err_no_nl_base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from("data: {\"error\":{\"message\":\"overloaded\"}}"))
            .unwrap()
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("nonl-err-recovered", true) }).await;

    seed_custom_provider("errnonl", &err_no_nl_base).await;
    seed_openai(&ok_base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-nonl-err",
        "models": ["errnonl/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-nonl-err",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_see("nonl-err-recovered")
        .assert_see("data: [DONE]");
}

#[laravel::test]
async fn claude_upstream_message_stop_without_message_delta_closes_responses_client(app: Application) {
    let base = start_mock_handler(|_| async move {
        let body = format!(
            "event: message_start\ndata: {}\n\nevent: content_block_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\nevent: message_stop\ndata: {}\n\n",
            json!({
                "type": "message_start",
                "message": {
                    "id": "msg_nd", "type": "message", "role": "assistant", "model": "claude-sonnet-4",
                    "content": [], "stop_reason": null, "stop_sequence": null,
                    "usage": { "input_tokens": 3, "output_tokens": 0 }
                }
            }),
            json!({
                "type": "content_block_start", "index": 0,
                "content_block": { "type": "text", "text": "" }
            }),
            json!({
                "type": "content_block_delta", "index": 0,
                "delta": { "type": "text_delta", "text": "claude-no-delta" }
            }),
            json!({ "type": "message_stop" }),
        );
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_provider_with_base("claude", &base).await;
    let key = seed_key().await;

    app::services::storage::observability::clear_request_details()
        .await
        .unwrap();
    let body = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "stream": true,
            "input": "hi",
        }))
        .await
        .text();
    assert!(body.contains("claude-no-delta"), "{body}");
    assert!(body.contains("response.completed"), "{body}");
    assert_eq!(
        app::services::storage::observability::list_request_details(5)
            .await
            .unwrap()[0]["status"],
        json!("success")
    );
}

#[laravel::test]
async fn finish_stream_preserves_usage_for_claude_and_responses_clients(app: Application) {
    let base = start_mock_handler(|_| async move {
        let usage_chunk = json!({
            "id": "chatcmpl-u",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4o-mini",
            "choices": [],
            "usage": { "prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18 },
        });
        let body = format!(
            "{}data: {usage_chunk}\n\ndata: [DONE]\n\n",
            sse_chunk("hello-usage", None)
        );
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;

    seed_openai(&base).await;
    let key = seed_key().await;

    let cl_body = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "max_tokens": 64,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .text();
    assert!(cl_body.contains("\"output_tokens\":7"), "{cl_body}");
    assert!(cl_body.contains("event: message_stop"), "{cl_body}");

    let rs_body = app
        .post("/api/v1/responses")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "input": "hi",
        }))
        .await
        .text();
    assert!(rs_body.contains("response.completed"), "{rs_body}");
    assert!(rs_body.contains("\"input_tokens\":11"), "{rs_body}");
    assert!(rs_body.contains("\"output_tokens\":7"), "{rs_body}");
    assert!(rs_body.contains("\"total_tokens\":18"), "{rs_body}");
}

#[laravel::test]
async fn pre_commit_empty_finish_without_done_fails_over_to_next_combo_member(app: Application) {
    let empty_fin_base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(sse_chunk("", Some("stop"))))
            .unwrap()
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("empty-finish-recovered", true) }).await;

    seed_custom_provider("emptyfin", &empty_fin_base).await;
    seed_openai(&ok_base).await;
    app::services::storage::combos::create(&json!({
        "name": "combo-empty-fin",
        "models": ["emptyfin/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "combo-empty-fin",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_see("empty-finish-recovered")
        .assert_see("data: [DONE]");
}
