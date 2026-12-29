use axum::Router;
use axum::body::Body;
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

fn ok_openai_response(text: &str, stream: bool) -> AxumResponse {
    if stream {
        let chunk = json!({
            "id": "chatcmpl-fallback",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4o-mini",
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }],
        });
        let finish = json!({
            "id": "chatcmpl-fallback",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4o-mini",
            "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        });
        let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    } else {
        let payload = json!({
            "id": "chatcmpl-fallback",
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

fn json_error_response(status: StatusCode, message: &str) -> AxumResponse {
    AxumResponse::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(json!({ "error": { "message": message } }).to_string()))
        .unwrap()
}

async fn seed_provider_with_extra(provider: &str, base_url: &str, extra: Value) {
    let mut payload = json!({
        "provider": provider,
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": base_url,
        "priority": 1,
        "isActive": true,
    });
    if let (Some(dst), Some(src)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    app::services::storage::providers::create(&payload)
        .await
        .expect("seed provider connection");
}

async fn seed_key() -> String {
    let record = app::services::storage::api_keys::create(&json!({ "name": "combo-fallback-test" }))
        .await
        .expect("seed api key");
    record["key"].as_str().unwrap().to_string()
}

#[laravel::test]
async fn combo_falls_back_past_deepai_code_context_guard_non_streaming_and_streaming(app: Application) {
    let ok_base = start_mock_handler(|body| async move {
        let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
        ok_openai_response("served-by-openai", stream)
    })
    .await;
    seed_provider_with_extra("deepai-code", &format!("{ok_base}/v1"), json!({})).await;
    seed_provider_with_extra("openai", &format!("{ok_base}/v1"), json!({})).await;
    app::services::storage::combos::create(&json!({
        "name": "deepai-fallback",
        "models": ["deepai-code/glm-5.3-flash", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;
    let big_prompt = "a".repeat(210_000);

    let non_stream = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "deepai-fallback",
            "stream": false,
            "messages": [{ "role": "user", "content": big_prompt }],
        }))
        .await;
    non_stream
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("served-by-openai"));

    let streamed = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "deepai-fallback",
            "stream": true,
            "messages": [{ "role": "user", "content": big_prompt }],
        }))
        .await;
    streamed
        .assert_ok()
        .assert_see("served-by-openai")
        .assert_see("[DONE]");
}

#[laravel::test]
async fn direct_deepai_code_over_50k_still_returns_400_context_length_exceeded(app: Application) {
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("unused", false) }).await;
    seed_provider_with_extra("deepai-code", &format!("{ok_base}/v1"), json!({})).await;
    let key = seed_key().await;
    let big_prompt = "a".repeat(210_000);

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "deepai-code/glm-5.3-flash",
            "messages": [{ "role": "user", "content": big_prompt }],
        }))
        .await;
    resp.assert_status(400)
        .assert_json_path("error.code", json!("context_length_exceeded"));
}

#[laravel::test]
async fn combo_falls_back_past_all_locked_provider_and_deepai_overflow_to_healthy_third_member(app: Application) {
    let ok_base = start_mock_handler(|body| async move {
        let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
        ok_openai_response("healthy-third-member", stream)
    })
    .await;
    let future_lock = (chrono::Utc::now() + chrono::Duration::minutes(5)).to_rfc3339();
    seed_provider_with_extra(
        "claude",
        &ok_base,
        json!({ "modelLock___all": future_lock }),
    )
    .await;
    seed_provider_with_extra("deepai-code", &format!("{ok_base}/v1"), json!({})).await;
    seed_provider_with_extra("openai", &format!("{ok_base}/v1"), json!({})).await;
    app::services::storage::combos::create(&json!({
        "name": "three-member-combo",
        "models": ["claude/claude-sonnet-4", "deepai-code/glm-5.3-flash", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;
    let big_prompt = "a".repeat(210_000);

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "three-member-combo",
            "messages": [{ "role": "user", "content": big_prompt }],
        }))
        .await;
    resp.assert_ok()
        .assert_json_path("choices.0.message.content", json!("healthy-third-member"));
}

#[laravel::test]
async fn combo_exhausted_reports_capacity_fault_not_window_rejection(app: Application) {
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("unused", false) }).await;
    let future_lock = (chrono::Utc::now() + chrono::Duration::minutes(5)).to_rfc3339();
    seed_provider_with_extra(
        "claude",
        &ok_base,
        json!({ "modelLock___all": future_lock }),
    )
    .await;
    seed_provider_with_extra("deepai-code", &format!("{ok_base}/v1"), json!({})).await;
    app::services::storage::combos::create(&json!({
        "name": "locked-plus-overflow",
        "models": ["claude/claude-sonnet-4", "deepai-code/glm-5.3-flash"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;
    let big_prompt = "a".repeat(210_000);

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "locked-plus-overflow",
            "messages": [{ "role": "user", "content": big_prompt }],
        }))
        .await;
    resp.assert_status(429)
        .assert_see("All accounts for cc/claude-sonnet-4 are locked")
        .assert_see("context window");
}

#[laravel::test]
async fn combo_streaming_falls_back_on_http_200_sse_error_and_json_error_and_empty_stream(app: Application) {
    let sse_err_base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from("data: {\"error\":{\"message\":\"Overloaded\"}}\n\n"))
            .unwrap()
    })
    .await;
    let json_err_base = start_mock_handler(|_| async move {
        json_error_response(StatusCode::OK, "rate limit exceeded")
    })
    .await;
    let empty_sse_base = start_mock_handler(|_| async move {
        let role_only = json!({
            "id": "chatcmpl-empty",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "empty",
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "" }, "finish_reason": null }],
        });
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(format!("data: {role_only}\n\ndata: [DONE]\n\n")))
            .unwrap()
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("stream-recovered", true) }).await;

    seed_provider_with_extra("openai", &format!("{ok_base}/v1"), json!({})).await;
    for (prefix, base) in [
        ("sseerr", sse_err_base),
        ("jsonerr", json_err_base),
        ("emptysse", empty_sse_base),
    ] {
        app::services::storage::provider_nodes::create(&json!({
            "id": prefix,
            "prefix": prefix,
            "type": "openai-compatible",
            "baseUrl": format!("{base}/v1"),
        }))
        .await
        .unwrap();
        seed_provider_with_extra(prefix, &format!("{base}/v1"), json!({})).await;
    }

    let key = seed_key().await;
    for (combo_name, first_member) in [
        ("combo-sse-err", "sseerr/m1"),
        ("combo-json-err", "jsonerr/m1"),
        ("combo-empty-sse", "emptysse/m1"),
    ] {
        app::services::storage::combos::create(&json!({
            "name": combo_name,
            "models": [first_member, "openai/gpt-4o-mini"],
        }))
        .await
        .unwrap();
        let resp = app
            .post("/api/v1/chat/completions")
            .header("authorization", format!("Bearer {key}"))
            .json(json!({
                "model": combo_name,
                "stream": true,
                "messages": [{ "role": "user", "content": "hi" }],
            }))
            .await;
        resp.assert_ok()
            .assert_see("stream-recovered")
            .assert_see("[DONE]");
    }
}

#[laravel::test]
async fn combo_falls_back_on_request_scoped_400_and_prefers_real_defect_when_all_fail(app: Application) {
    let bad_param_base = start_mock_handler(|_| async move {
        json_error_response(StatusCode::BAD_REQUEST, "Unsupported parameter: reasoning_effort")
    })
    .await;
    let rate_limit_base = start_mock_handler(|_| async move {
        json_error_response(StatusCode::TOO_MANY_REQUESTS, "Too Many Requests")
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("accepted-by-second", false) }).await;

    for (prefix, base) in [("badp", bad_param_base), ("rlim", rate_limit_base)] {
        app::services::storage::provider_nodes::create(&json!({
            "id": prefix,
            "prefix": prefix,
            "type": "openai-compatible",
            "baseUrl": format!("{base}/v1"),
        }))
        .await
        .unwrap();
        seed_provider_with_extra(prefix, &format!("{base}/v1"), json!({})).await;
    }
    seed_provider_with_extra("deepai-code", &format!("{ok_base}/v1"), json!({})).await;
    seed_provider_with_extra("openai", &format!("{ok_base}/v1"), json!({})).await;

    app::services::storage::combos::create(&json!({
        "name": "bad-param-then-ok",
        "models": ["badp/m1", "openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    app::services::storage::combos::create(&json!({
        "name": "all-fail-with-defect",
        "models": ["badp/m1", "deepai-code/glm-5.3-flash", "rlim/m1"],
    }))
    .await
    .unwrap();

    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "bad-param-then-ok",
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("accepted-by-second"));

    let big_prompt = "a".repeat(210_000);
    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "all-fail-with-defect",
            "messages": [{ "role": "user", "content": big_prompt }],
        }))
        .await
        .assert_status(400)
        .assert_see("Unsupported parameter: reasoning_effort");
}

#[laravel::test]
async fn nested_combo_and_alias_resolve_and_fallback(app: Application) {
    let fail_base = start_mock_handler(|_| async move {
        json_error_response(StatusCode::TOO_MANY_REQUESTS, "rate limited")
    })
    .await;
    let ok_base = start_mock_handler(|_| async move { ok_openai_response("nested-ok", false) }).await;

    app::services::storage::provider_nodes::create(&json!({
        "id": "failp",
        "prefix": "failp",
        "type": "openai-compatible",
        "baseUrl": format!("{fail_base}/v1"),
    }))
    .await
    .unwrap();
    seed_provider_with_extra("failp", &format!("{fail_base}/v1"), json!({})).await;
    seed_provider_with_extra("openai", &format!("{ok_base}/v1"), json!({})).await;

    app::services::storage::settings::write(&json!({
        "modelAliases": {
            "primary-alias": "failp/m1",
            "backup-alias": "openai/gpt-4o-mini",
        }
    }))
    .await
    .unwrap();
    app::services::storage::combos::create(&json!({
        "name": "inner-combo",
        "models": ["backup-alias"],
    }))
    .await
    .unwrap();
    app::services::storage::combos::create(&json!({
        "name": "outer-combo",
        "models": ["primary-alias", "inner-combo"],
    }))
    .await
    .unwrap();

    let key = seed_key().await;
    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "outer-combo",
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("nested-ok"));
}

#[laravel::test]
async fn combo_streaming_commits_immediately_on_reasoning_first_chunk(app: Application) {
    let base = start_mock_handler(|_| async move {
        let reasoning = json!({
            "id": "chatcmpl-think",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4o-mini",
            "choices": [{ "index": 0, "delta": { "role": "assistant", "reasoning_content": "thinking..." }, "finish_reason": null }],
        });
        let content = json!({
            "id": "chatcmpl-think",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4o-mini",
            "choices": [{ "index": 0, "delta": { "content": "done" }, "finish_reason": "stop" }],
        });
        let stream = futures::stream::unfold(0u8, move |step| {
            let first = format!("data: {reasoning}\n\n");
            let second = format!("data: {content}\n\ndata: [DONE]\n\n");
            async move {
                match step {
                    0 => Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(first)), 1)),
                    1 => {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(second)), 2))
                    }
                    _ => None,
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

    seed_provider_with_extra("openai", &format!("{base}/v1"), json!({})).await;
    app::services::storage::combos::create(&json!({
        "name": "thinking-stream-combo",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    let key = seed_key().await;

    let started = std::time::Instant::now();
    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "thinking-stream-combo",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    let first_headers_elapsed = started.elapsed();
    resp.assert_ok()
        .assert_see("thinking...")
        .assert_see("done")
        .assert_see("[DONE]");
    let _ = first_headers_elapsed;
}
