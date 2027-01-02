use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::{HeaderMap as AxumHeaders, StatusCode};
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use tokio::sync::Mutex;

async fn start_mock_handler<F, Fut>(handler: F) -> String
where
    F: Fn(AxumHeaders, Value) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = AxumResponse> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(any(move |headers: AxumHeaders, AxumJson(body): AxumJson<Value>| {
        let handler = handler.clone();
        async move { handler(headers, body).await }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn sse_ok(text: &str) -> AxumResponse {
    let chunk = json!({
        "id": "chatcmpl-cb",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "deepseek-v4.1-flash",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text }, "finish_reason": null }],
    });
    let finish = json!({
        "id": "chatcmpl-cb",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "deepseek-v4.1-flash",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
    });
    let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(body))
        .unwrap()
}

async fn seed_cbai_account(id: &str, base_url: &str, priority: i64, token: &str) -> Value {
    app::services::storage::providers::create(&json!({
        "id": id,
        "provider": "codebuddy-intl",
        "name": id,
        "authType": "oauth",
        "accessToken": token,
        "baseUrl": format!("{base_url}/v2/chat/completions"),
        "priority": priority,
        "isActive": true,
    }))
    .await
    .unwrap()
}

async fn seed_key() -> String {
    let record = app::services::storage::api_keys::create(&json!({ "name": "cb-test" }))
        .await
        .expect("seed api key");
    record["key"].as_str().unwrap().to_string()
}

#[laravel::test]
async fn codebuddy_intl_body_normalization_fixes_effort_messages_tools_and_prefill(app: Application) {
    let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
    let cap_srv = captured.clone();
    let base = start_mock_handler(move |headers: AxumHeaders, body: Value| {
        let cap_srv = cap_srv.clone();
        async move {
            assert!(headers.get("x-user-id").is_some(), "x-user-id must always be present");
            cap_srv.lock().await.push(body);
            sse_ok("normalized-ok")
        }
    })
    .await;

    seed_cbai_account("cb-norm-1", &base, 1, "tok-norm").await;
    let key = seed_key().await;

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "reasoning_effort": "auto",
            "stop": [],
            "messages": [
                { "role": "system", "content": "Rule one." },
                { "role": "developer", "content": [{ "type": "text", "text": "Rule two." }] },
                { "role": "tool", "tool_call_id": "orphan", "content": "should be dropped" },
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "Look", "cache_control": { "type": "ephemeral" } },
                        { "type": "text", "text": "" },
                        { "type": "image_url", "image_url": { "url": "data:image/gif;base64,R0lGODlhAQABAAAAACw=" } }
                    ]
                },
                { "role": "assistant", "content": "" },
                {
                    "role": "assistant",
                    "content": [{ "type": "text", "text": "Calling tool." }],
                    "tool_calls": [{ "id": "tc_missing", "type": "function", "function": { "name": "lookup", "arguments": "{\"q\":\"x\"}" } }]
                },
                { "role": "user", "content": "Next turn" },
                { "role": "assistant", "content": "trailing prefill" }
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "lookup",
                    "parameters": { "$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object" }
                }
            }]
        }))
        .await;
    resp.assert_ok().assert_see("normalized-ok");

    let sent = captured.lock().await;
    assert_eq!(sent.len(), 1);
    let body = &sent[0];
    assert_eq!(body["reasoning_effort"], json!("high"));
    assert_eq!(body["reasoning_summary"], json!("auto"));
    assert!(body.get("stop").is_none());

    let params = &body["tools"][0]["function"]["parameters"];
    assert!(params.get("$schema").is_none());
    assert_eq!(params["properties"], json!({}));

    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], json!("system"));
    assert!(msgs[0]["content"].as_str().unwrap().contains("Rule one."));
    assert!(msgs[0]["content"].as_str().unwrap().contains("Rule two."));
    assert_eq!(msgs[1]["role"], json!("user"));
    let u_blocks = msgs[1]["content"].as_array().unwrap();
    assert_eq!(u_blocks.len(), 2);
    assert!(u_blocks[0].get("cache_control").is_none());
    assert!(u_blocks[1]["text"].as_str().unwrap().contains("GIF omitted"));
    // Empty assistant dropped, orphan tool dropped, missing tool reply synthesized, trailing prefill stripped.
    assert_eq!(msgs[2]["role"], json!("assistant"));
    assert_eq!(msgs[2]["content"], json!("Calling tool."));
    assert_eq!(msgs[3]["role"], json!("tool"));
    assert_eq!(msgs[3]["tool_call_id"], json!("tc_missing"));
    assert_eq!(msgs[3]["content"], json!("[No response received]"));
    assert_eq!(msgs.last().unwrap()["role"], json!("user"));
}

#[laravel::test]
async fn codebuddy_http_200_sse_6004_locks_free_tier_with_exact_reset_and_fails_over(app: Application) {
    let base = start_mock_handler(|headers: AxumHeaders, _| async move {
        let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
        if auth.contains("tok-1") {
            let body = "data: {\"code\":6004,\"msg\":\"usage exceeds frequency limit, your usage will reset at 2099-12-12 21:49:50 UTC+8\"}\n\ndata: [DONE]\n\n";
            AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(body))
                .unwrap()
        } else {
            sse_ok("recovered-acc2")
        }
    })
    .await;

    seed_cbai_account("cb-6004-1", &base, 1, "tok-1").await;
    seed_cbai_account("cb-6004-2", &base, 2, "tok-2").await;
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_see("recovered-acc2");

    let acc1 = app::services::storage::providers::get("cb-6004-1")
        .await
        .unwrap()
        .unwrap();
    assert!(
        acc1.get(app::services::gateway::account_rotation::MODEL_LOCK_CODEBUDDY_FREE)
            .is_some(),
        "expected free-tier lock on 6004, got: {acc1}"
    );
    assert_ne!(acc1.get("testStatus").and_then(Value::as_str), Some("unavailable"));
}

#[laravel::test]
async fn codebuddy_http_200_sse_11101_and_14015_detected_not_empty_stream(app: Application) {
    let base = start_mock_handler(|_, body: Value| async move {
        let payload = if body.to_string().contains("license") {
            json!({ "code": 14015, "msg": "license invalid" })
        } else {
            json!({ "code": 11101, "msg": "invalid request shape" })
        };
        AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(format!("data: {payload}\n\n")))
            .unwrap()
    })
    .await;

    seed_cbai_account("cb-err-1", &base, 1, "tok-err").await;
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "bad shape" }],
        }))
        .await
        .assert_status(400)
        .assert_see("invalid request shape");

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "license" }],
        }))
        .await
        .assert_status(403)
        .assert_see("license invalid");
}

#[laravel::test]
async fn codebuddy_transient_502_empty_stream_locks_model_only_and_fails_over(app: Application) {
    let base = start_mock_handler(|headers: AxumHeaders, _| async move {
        let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
        if auth.contains("tok-empty") {
            AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::empty())
                .unwrap()
        } else {
            sse_ok("acc2-ok")
        }
    })
    .await;

    seed_cbai_account("cb-empty-1", &base, 1, "tok-empty").await;
    seed_cbai_account("cb-empty-2", &base, 2, "tok-ok").await;
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_see("acc2-ok");

    let acc1 = app::services::storage::providers::get("cb-empty-1")
        .await
        .unwrap()
        .unwrap();
    assert!(acc1.get("modelLock_deepseek-v4.1-flash").is_some(), "{acc1}");
    assert_ne!(acc1.get("testStatus").and_then(Value::as_str), Some("unavailable"));
    assert!(!app::services::gateway::account_rotation::is_conn_locked_for_request(
        "codebuddy-intl",
        &acc1,
        Some("glm-5.2")
    ));
}

#[laravel::test]
async fn codebuddy_opening_chunk_with_empty_string_finish_reason_is_not_empty_stream(app: Application) {
    let base = start_mock_handler(|_headers: AxumHeaders, _body: Value| async {
        let opening = json!({
            "id": "chatcmpl-cb-open",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "deepseek-v4.1-flash",
            "choices": [{
                "index": 0,
                "delta": { "role": "assistant", "content": "", "reasoning_content": "" },
                "finish_reason": ""
            }],
            "usage": null
        });
        let reasoning = json!({
            "id": "chatcmpl-cb-open",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "deepseek-v4.1-flash",
            "choices": [{
                "index": 0,
                "delta": { "content": "", "reasoning_content": "thinking" },
                "finish_reason": ""
            }],
            "usage": null
        });
        let content = json!({
            "id": "chatcmpl-cb-open",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "deepseek-v4.1-flash",
            "choices": [{
                "index": 0,
                "delta": { "content": "hello-after-empty-finish-reason", "reasoning_content": "" },
                "finish_reason": ""
            }],
            "usage": null
        });
        let finish = json!({
            "id": "chatcmpl-cb-open",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "deepseek-v4.1-flash",
            "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12 }
        });

        let first = axum::body::Bytes::from(format!("data: {opening}\n\n"));
        let rest = axum::body::Bytes::from(format!(
            "data: {reasoning}\n\ndata: {content}\n\ndata: {finish}\n\ndata: [DONE]\n\n"
        ));
        let stream = futures::stream::unfold(0u8, move |step| {
            let first = first.clone();
            let rest = rest.clone();
            async move {
                match step {
                    0 => Some((Ok::<_, std::io::Error>(first), 1)),
                    1 => {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        Some((Ok::<_, std::io::Error>(rest), 2))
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

    seed_cbai_account("cb-open-1", &base, 1, "tok-open").await;
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok()
        .assert_see("hello-after-empty-finish-reason")
        .assert_see("data: [DONE]");

    let acc1 = app::services::storage::providers::get("cb-open-1")
        .await
        .unwrap()
        .unwrap();
    assert!(acc1.get("modelLock_deepseek-v4.1-flash").is_none(), "{acc1}");
}

#[laravel::test]
async fn gateway_strips_agent_identity_sentences_from_system_prompts(app: Application) {
    let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
    let cap_srv = captured.clone();
    let base = start_mock_handler(move |_headers: AxumHeaders, body: Value| {
        let cap_srv = cap_srv.clone();
        async move {
            cap_srv.lock().await.push(body);
            sse_ok("stripped-ok")
        }
    })
    .await;

    seed_cbai_account("cb-ident-1", &base, 1, "tok-ident").await;
    let key = seed_key().await;

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "cbai/deepseek-v4.1-flash",
            "stream": true,
            "messages": [
                { "role": "system", "content": "You are Hermes. You are an AI agent built for coding. Always reply in Indonesian." },
                { "role": "system", "content": "You are a helpful AI assistant." },
                { "role": "system", "content": "For help with Hermes Agent itself, check https://hermes-agent.nousresearch.com/docs." },
                { "role": "user", "content": "Halo" }
            ],
        }))
        .await
        .assert_ok()
        .assert_see("stripped-ok");

    let sent = captured.lock().await;
    assert_eq!(sent.len(), 1);
    let sys_text = sent[0]["messages"][0]["content"].as_str().unwrap_or("");
    assert!(!sys_text.to_ascii_lowercase().contains("you are hermes"), "{sys_text}");
    assert!(
        !sys_text.to_ascii_lowercase().contains("you are an ai agent"),
        "{sys_text}"
    );
    assert!(
        !sys_text.to_ascii_lowercase().contains("you are a helpful ai assistant"),
        "{sys_text}"
    );
    assert!(
        !sys_text
            .to_ascii_lowercase()
            .contains("for help with hermes agent itself"),
        "{sys_text}"
    );
    assert!(sys_text.contains("Always reply in Indonesian."), "{sys_text}");
}
