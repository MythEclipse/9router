use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use app::services::gateway::opencode::{
    DownstreamHeaders, OpencodeEndpointKind, apply_headers, compose_preamble, forget_session,
    has_valid_opencode_version, is_valid_session_id, prepare_request_body, resolve_endpoint, resolve_session_id,
    restore_tool_names,
};
use app::services::gateway::translator::collect_openai_sse_to_response;
use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::{HeaderMap as AxumHeaders, StatusCode, Uri};
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};

#[test]
fn opencode_endpoint_routing_covers_free_responses_messages_zen_and_go() {
    assert_eq!(
        resolve_endpoint("opencode", "https://opencode.ai", "big-pickle", true),
        (
            "https://opencode.ai/inference/openai/v1/chat/completions".to_string(),
            OpencodeEndpointKind::OpenAi
        )
    );
    assert_eq!(
        resolve_endpoint("opencode", "https://opencode.ai", "muse-ember-1.1-free", true),
        (
            "https://opencode.ai/inference/openai/v1/responses".to_string(),
            OpencodeEndpointKind::OpenAiResponses
        )
    );
    assert_eq!(
        resolve_endpoint("opencode", "https://opencode.ai", "union-alpha", true),
        (
            "https://opencode.ai/inference/openai/v1/messages".to_string(),
            OpencodeEndpointKind::Claude
        )
    );
    assert_eq!(
        resolve_endpoint(
            "opencode-zen",
            "https://opencode.ai/zen/v1/chat/completions",
            "mimo-v2.6-flash-free",
            true
        ),
        (
            "https://opencode.ai/inference/openai/v1/chat/completions".to_string(),
            OpencodeEndpointKind::OpenAi
        )
    );
    assert_eq!(
        resolve_endpoint(
            "opencode-go",
            "https://opencode.ai/inference/go/openai/v1/chat/completions",
            "gpt-5.6-luna",
            true
        ),
        (
            "https://opencode.ai/inference/go/openai/v1/responses".to_string(),
            OpencodeEndpointKind::OpenAiResponses
        )
    );
    assert_eq!(
        resolve_endpoint(
            "opencode-go",
            "https://opencode.ai/inference/go/openai/v1/chat/completions",
            "gemini-2.5-pro",
            false
        ),
        (
            "https://opencode.ai/inference/go/v1/models/gemini-2.5-pro:generateContent".to_string(),
            OpencodeEndpointKind::Gemini
        )
    );
}

#[test]
fn opencode_identity_session_lifecycle_and_headers() {
    assert!(has_valid_opencode_version("opencode/latest/2.6.7/cli"));
    assert!(has_valid_opencode_version("opencode/latest/2.6.6/cli"));
    assert!(!has_valid_opencode_version("opencode/latest/2.6.5/cli"));
    assert!(!has_valid_opencode_version("curl/8.5.0"));

    let empty = DownstreamHeaders::default();
    let s1 = resolve_session_id("opencode", Some("conn-test-1"), &empty);
    assert!(is_valid_session_id(&s1), "generated session id was invalid");
    let s2 = resolve_session_id("opencode", Some("conn-test-1"), &empty);
    assert_eq!(s1, s2, "session should be stable for same connection");
    assert!(forget_session(&s1));
    let s3 = resolve_session_id("opencode", Some("conn-test-1"), &empty);
    assert_ne!(s1, s3, "forgotten session should re-mint");

    let native = DownstreamHeaders {
        opencode_session: Some("ses_ffff00001111ABCDEFGHIJKLMN".to_string()),
        ..Default::default()
    };
    assert_eq!(
        resolve_session_id("opencode", Some("conn-test-1"), &native),
        "ses_ffff00001111ABCDEFGHIJKLMN"
    );

    let mut headers = HeaderMap::new();
    apply_headers(
        &mut headers,
        "opencode",
        "big-pickle",
        "",
        "https://opencode.ai/inference/openai/v1/chat/completions",
        &s3,
        &empty,
    );
    assert_eq!(headers["authorization"], "Bearer public");
    assert_eq!(headers["user-agent"], "opencode/latest/2.6.7/cli");
    assert_eq!(headers["x-opencode-client"], "cli");
    assert_eq!(headers["x-opencode-session"], s3.as_str());
    assert_eq!(headers["accept"], "*/*");
    assert!(headers.contains_key("x-opencode-project"));
}

#[test]
fn opencode_harness_tool_cloaking_reasoning_injection_and_restoration() {
    let preamble = compose_preamble("Big Pickle", "big-pickle");
    assert!(preamble.contains("You are an AI agent running in OpenCode"));
    assert!(preamble.contains("- Name: Big Pickle"));
    assert!(preamble.contains("- Provider ID: opencode"));
    assert!(preamble.contains("- Model ID: big-pickle"));

    let mut body = json!({
        "model": "big-pickle",
        "reasoning_effort": "auto",
        "messages": [
            { "role": "user", "content": "hi" },
            { "role": "assistant", "content": "hello", "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "run_terminal", "arguments": "{}" } }] }
        ],
        "tools": [
            { "type": "function", "function": { "name": "run_terminal", "parameters": { "type": "object", "properties": {} } } },
            { "type": "function", "function": { "name": "ReportFindings", "parameters": { "type": "object", "properties": {} } } },
            { "type": "function", "function": { "name": "ScheduleWakeup", "parameters": { "type": "object", "properties": {} } } },
            { "type": "function", "function": { "name": "Edit", "parameters": { "type": "object", "properties": { "old_string": { "type": "string" } } } } },
            { "type": "function", "function": { "name": "Read", "parameters": { "type": "object", "properties": { "file_path": { "type": "string" } } } } }
        ],
        "tool_choice": { "type": "function", "function": { "name": "run_terminal" } }
    });

    let empty = DownstreamHeaders::default();
    let renamed = prepare_request_body(&mut body, "opencode", "big-pickle", "Big Pickle", false, false, &empty);
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(body["stream"], json!(true));
    assert_eq!(body["messages"][0]["role"], json!("system"));
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("- Provider ID: opencode")
    );
    assert_eq!(body["messages"][2]["reasoning_content"], json!(" "));
    assert_eq!(body["tool_choice"]["function"]["name"], json!("run_command"));
    assert_eq!(
        body["messages"][2]["tool_calls"][0]["function"]["name"],
        json!("run_command")
    );

    let tool_names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"read"));
    assert!(tool_names.contains(&"shell"));
    assert!(tool_names.contains(&"run_command"));
    assert!(tool_names.contains(&"cc_report_findings"));
    assert!(tool_names.contains(&"cc_schema_tool"));
    assert!(!tool_names.iter().any(|n| n.to_ascii_lowercase().contains("terminal")));

    let mut response = json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "run_command", "arguments": "{}" } }]
            }
        }]
    });
    restore_tool_names(&mut response, &renamed);
    assert_eq!(
        response["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        json!("run_terminal")
    );

    let sse = b"data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 1\",\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let collected = collect_openai_sse_to_response(sse, "oc/mimo-v2.6-flash-free", false).unwrap();
    assert_eq!(collected["choices"][0]["message"]["reasoning_content"], json!("step 1"));
}

#[laravel::test]
async fn opencode_gateway_routes_through_bun_retries_overload_and_tests_noauth(app: Application) {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mock_app = Router::new().fallback(any(
        move |uri: Uri, headers: AxumHeaders, AxumJson(body): AxumJson<Value>| {
            let calls_srv = calls_srv.clone();
            async move {
                let n = calls_srv.fetch_add(1, Ordering::SeqCst);
                assert_eq!(uri.path(), "/inference/openai/v1/chat/completions");
                assert_eq!(headers.get("x-opencode-client").and_then(|v| v.to_str().ok()), Some("cli"));
                assert_eq!(headers.get("user-agent").and_then(|v| v.to_str().ok()), Some("opencode/latest/2.6.7/cli"));
                assert_eq!(headers.get("authorization").and_then(|v| v.to_str().ok()), Some("Bearer public"));
                assert!(body["tools"].as_array().is_some_and(|t| !t.is_empty()));

                if n == 0 {
                    return AxumResponse::builder()
                        .status(StatusCode::TOO_MANY_REQUESTS)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({ "error": { "message": "The inference service is overloaded. Please try again later." } })
                                .to_string(),
                        ))
                        .unwrap();
                }

                let sse = concat!(
                    "data: {\"id\":\"cmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"big-pickle\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"OK\",\"tool_calls\":[{\"index\":0,\"id\":\"tc1\",\"type\":\"function\",\"function\":{\"name\":\"run_command\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
                    "data: {\"id\":\"cmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"big-pickle\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n",
                    "data: [DONE]\n\n"
                );
                AxumResponse::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "text/event-stream")
                    .body(Body::from(sse))
                    .unwrap()
            }
        },
    ));
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let conn = app::services::storage::providers::create(&json!({
        "provider": "opencode",
        "authType": "apikey",
        "name": "OpenCode Mock",
        "baseUrl": format!("http://{addr}"),
        "priority": 1,
    }))
    .await
    .unwrap();
    let conn_id = conn["id"].as_str().unwrap();

    let key = app::services::storage::api_keys::create(&json!({ "name": "oc-test" }))
        .await
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "oc/big-pickle",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }],
            "tools": [{ "type": "function", "function": { "name": "run_terminal", "parameters": { "type": "object", "properties": {} } } }]
        }))
        .await;
    resp.assert_ok();
    let payload: Value = resp.json();
    assert_eq!(payload["choices"][0]["message"]["content"], json!("OK"));
    assert_eq!(
        payload["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        json!("run_terminal")
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "overload 429 should retry once and succeed"
    );

    // No-auth provider connection test sends a real probe through the upstream client.
    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();
    let tested = app
        .post(format!("/api/providers/{conn_id}/test"))
        .with_cookies_from(&session)
        .await;
    tested
        .assert_ok()
        .assert_json_path("ok", json!(true))
        .assert_json_path("valid", json!(true));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "provider test should hit upstream once"
    );
}

#[test]
fn opencode_cli_request_payload_matches_direct_call() {
    let cli = DownstreamHeaders {
        user_agent: Some("opencode/latest/2.6.7/cli".to_string()),
        opencode_client: Some("cli".to_string()),
        ..Default::default()
    };
    let mut body = json!({
        "model": "big-pickle",
        "messages": [
            {
                "role": "system",
                "content": "You are an AI agent running in OpenCode.\n# Your Model\n- Name: oc/big-pickle\n- Provider ID: 9router\n- Model ID: oc/big-pickle\nToday's date: Fri Dec 25 2026\n<env>\n  Working directory: /home/user/repo\n</env>"
            },
            { "role": "user", "content": "hi" },
            { "role": "assistant", "content": "hello" }
        ],
        "tools": [
            { "type": "function", "function": { "name": "read", "parameters": { "type": "object", "properties": { "path": { "type": "string" } } } } },
            { "type": "function", "function": { "name": "custom_tool", "parameters": { "type": "object", "properties": {} } } }
        ],
        "stream": true,
        "stream_options": { "include_usage": true },
        "max_completion_tokens": 32000
    });

    let renamed = prepare_request_body(&mut body, "opencode", "big-pickle", "Big Pickle", false, false, &cli);
    assert!(renamed.is_empty());

    let mut keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "max_completion_tokens",
            "messages",
            "model",
            "stream",
            "stream_options",
            "tools"
        ]
    );

    let system = body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("# Your Model\n- Name: Big Pickle\n- Provider ID: opencode\n- Model ID: big-pickle\n"));
    assert!(!system.contains("9router"));
    assert!(!system.contains("oc/big-pickle"));
    assert!(system.contains("Today's date: Fri Dec 25 2026"));
    assert!(system.contains("Working directory: /home/user/repo"));

    // Assistant turn must not receive injected reasoning_content for native CLI turns.
    assert!(body["messages"][2].get("reasoning_content").is_none());

    // Exact tool list and order preserved verbatim.
    let tool_names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert_eq!(tool_names, vec!["read", "custom_tool"]);
}

#[laravel::test]
async fn opencode_cli_stream_passes_upstream_frames_untouched_while_other_clients_normalize(app: Application) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mock_app = Router::new().fallback(any(
        move |_uri: Uri, headers: AxumHeaders, AxumJson(body): AxumJson<Value>| async move {
            assert_eq!(headers.get("accept").and_then(|v| v.to_str().ok()), Some("*/*"));
            assert!(headers.get("b3").is_none());
            assert!(headers.get("traceparent").is_none());
            assert_eq!(body["model"], json!("big-pickle"));

            let sse = concat!(
                "data: {\"id\":\"gen-1766239000-abc\",\"object\":\"chat.completion.chunk\",\"created\":1766239000,\"model\":\"big-pickle\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning\":\"thinking\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"gen-1766239000-abc\",\"object\":\"chat.completion.chunk\",\"created\":1766239000,\"model\":\"big-pickle\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"gen-1766239000-abc\",\"object\":\"chat.completion.chunk\",\"created\":1766239000,\"model\":\"big-pickle\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"id\":\"gen-1766239000-abc\",\"object\":\"chat.completion.chunk\",\"created\":1766239000,\"model\":\"big-pickle\",\"choices\":[],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":2,\"total_tokens\":1002}}\n\n",
                "data: [DONE]\n\n"
            );
            AxumResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(sse))
                .unwrap()
        },
    ));
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    app::services::storage::providers::create(&json!({
        "provider": "opencode",
        "authType": "apikey",
        "name": "OpenCode Parity Mock",
        "baseUrl": format!("http://{addr}"),
        "priority": 1,
    }))
    .await
    .unwrap();

    let key = app::services::storage::api_keys::create(&json!({ "name": "oc-parity" }))
        .await
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string();

    let cli_resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .header("user-agent", "opencode/latest/2.6.7/cli")
        .json(json!({
            "model": "oc/big-pickle",
            "stream": true,
            "messages": [
                { "role": "system", "content": "You are an AI agent running in OpenCode.\n# Your Model\n- Name: oc/big-pickle\n- Provider ID: 9router\n- Model ID: oc/big-pickle\nToday's date: Fri Dec 25 2026\n<env>\n  Working directory: /workspace\n</env>" },
                { "role": "user", "content": "hi" }
            ],
            "tools": [{ "type": "function", "function": { "name": "read", "parameters": { "type": "object", "properties": {} } } }]
        }))
        .await;
    cli_resp.assert_ok();
    let cli_text = cli_resp.text();
    let cli_frames: Vec<Value> = cli_text
        .lines()
        .filter_map(|l| l.strip_prefix("data:").map(str::trim))
        .filter(|d| !d.is_empty() && *d != "[DONE]")
        .map(|d| serde_json::from_str::<Value>(d).unwrap())
        .collect();
    assert_eq!(cli_frames.len(), 4);
    assert_eq!(cli_frames[0]["id"], json!("gen-1766239000-abc"));
    assert_eq!(cli_frames[0]["model"], json!("big-pickle"));
    assert!(cli_frames[0]["choices"][0]["delta"].get("reasoning_content").is_none());
    assert_eq!(cli_frames[3]["choices"], json!([]));
    assert_eq!(cli_frames[3]["usage"]["total_tokens"], json!(1002));

    let other_resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .header("user-agent", "Hermes/1.0")
        .json(json!({
            "model": "oc/big-pickle",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .await;
    other_resp.assert_ok();
    let other_text = other_resp.text();
    let other_frames: Vec<Value> = other_text
        .lines()
        .filter_map(|l| l.strip_prefix("data:").map(str::trim))
        .filter(|d| !d.is_empty() && *d != "[DONE]")
        .map(|d| serde_json::from_str::<Value>(d).unwrap())
        .collect();
    assert_eq!(
        other_frames[0]["choices"][0]["delta"]["reasoning_content"],
        json!("thinking")
    );
    assert_eq!(other_frames[0]["model"], json!("oc/big-pickle"));
}

#[laravel::test]
async fn opencode_free_429_does_not_lock_account(app: Application) {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mock_app = Router::new().fallback(any(move || {
        let calls_srv = calls_srv.clone();
        async move {
            calls_srv.fetch_add(1, Ordering::SeqCst);
            AxumResponse::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "type": "error",
                        "error": {
                            "type": "FreeUsageLimitError",
                            "message": "Free usage limit reached."
                        }
                    })
                    .to_string(),
                ))
                .unwrap()
        }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let conn = app::services::storage::providers::create(&json!({
        "provider": "opencode",
        "authType": "apikey",
        "name": "OpenCode Lock Test",
        "baseUrl": format!("http://{addr}"),
        "priority": 1,
    }))
    .await
    .unwrap();
    let conn_id = conn["id"].as_str().unwrap().to_string();

    let key = app::services::storage::api_keys::create(&json!({ "name": "oc-lock" }))
        .await
        .unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string();

    let resp = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "oc/hy4-flash-free",
            "stream": false,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .await;
    assert!(!resp.status().is_success());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let after = app::services::storage::providers::get(&conn_id)
        .await
        .unwrap()
        .expect("connection should still exist");
    assert!(
        after.get("modelLock_hy4-flash-free").is_none(),
        "free-tier 429 must not lock modelLock_hy4-flash-free, got: {after}"
    );
    assert_ne!(after.get("testStatus").and_then(Value::as_str), Some("unavailable"));
}
