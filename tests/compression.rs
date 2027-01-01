use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use tokio::sync::Mutex;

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
    let record = app::services::storage::api_keys::create(&json!({ "name": "compression-test" }))
        .await
        .expect("seed api key");
    record["key"].as_str().unwrap().to_string()
}

fn openai_ok(text: &str) -> AxumResponse {
    let payload = json!({
        "id": "chatcmpl-comp",
        "object": "chat.completion",
        "created": 1,
        "model": "gpt-4o-mini",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": text },
            "finish_reason": "stop",
        }],
        "usage": { "prompt_tokens": 120, "completion_tokens": 20, "total_tokens": 140 },
    });
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

#[laravel::test]
async fn checkpoint_v1_and_v2_crud_and_session_filtering(app: Application) {
    let key = seed_key().await;
    let auth = format!("Bearer {key}");

    app.post("/api/v2/checkpoints")
        .json(json!({ "messages": [{ "role": "user", "content": "hi" }] }))
        .await
        .assert_status(401);

    app.post("/api/v2/checkpoints")
        .header("authorization", &auth)
        .json(json!({ "session_id": "empty" }))
        .await
        .assert_status(400);

    let chk_a: Value = app
        .post("/api/v2/checkpoints")
        .header("authorization", &auth)
        .json(json!({
            "session_id": "sess-a",
            "model": "openai/gpt-4o-mini",
            "messages": [
                { "role": "system", "content": "You are helpful." },
                { "role": "user", "content": "First question in session A" }
            ],
        }))
        .await
        .assert_ok()
        .json();
    let id_a = chk_a["id"].as_str().unwrap().to_string();
    assert!(id_a.starts_with("chk_"), "{chk_a}");
    assert_eq!(chk_a["api_version"], json!("v2"));
    assert_eq!(chk_a["status"], json!("ready"));
    assert!(chk_a["estimated_tokens"].as_u64().unwrap() > 0);

    let chk_b: Value = app
        .post("/api/v1/checkpoints")
        .header("authorization", &auth)
        .json(json!({
            "session_id": "sess-b",
            "messages": [{ "role": "user", "content": "Session B message" }],
        }))
        .await
        .assert_ok()
        .json();
    let id_b = chk_b["id"].as_str().unwrap().to_string();

    let list_a: Value = app
        .get("/api/v2/checkpoints?session_id=sess-a")
        .header("authorization", &auth)
        .await
        .assert_ok()
        .json();
    let arr = list_a["data"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["id"], json!(id_a));
    assert!(arr[0].get("messages").is_none(), "list should return metadata only");

    let full_a: Value = app
        .get(format!("/api/v2/checkpoints/{id_a}"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .json();
    assert_eq!(full_a["messages"].as_array().unwrap().len(), 2);

    app.delete(format!("/api/v2/checkpoints/{id_a}"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("deleted", json!(true));
    app.get(format!("/api/v2/checkpoints/{id_a}"))
        .header("authorization", &auth)
        .await
        .assert_status(404);

    app.get(format!("/api/v1/checkpoints/{id_b}"))
        .header("authorization", &auth)
        .await
        .assert_ok();
}

#[laravel::test]
async fn hybrid_compress_summarizes_via_llm_saves_checkpoint_and_preserves_tool_pairs(app: Application) {
    let seen_models = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen_models.clone();
    let base = start_mock_handler(move |body: Value| {
        let seen_srv = seen_srv.clone();
        async move {
            if let Some(m) = body.get("model").and_then(Value::as_str) {
                seen_srv.lock().await.push(m.to_string());
            }
            openai_ok("Summary: user edited chat.rs and fixed EOF.")
        }
    })
    .await;

    seed_openai(&base).await;
    let key = seed_key().await;
    let auth = format!("Bearer {key}");

    let messages = json!([
        { "role": "system", "content": "Always answer concisely." },
        { "role": "user", "content": "Turn 1: check chat.rs" },
        { "role": "assistant", "content": "Turn 1 reply: inspecting chat.rs" },
        { "role": "user", "content": "Turn 2: find the EOF bug" },
        { "role": "assistant", "content": "Turn 2 reply: found missing check" },
        { "role": "user", "content": "Turn 3: patch it" },
        {
            "role": "assistant",
            "content": "",
            "tool_calls": [{ "id": "call_1", "type": "function", "function": { "name": "edit_file", "arguments": "{}" } }]
        },
        { "role": "tool", "tool_call_id": "call_1", "content": "ok edited" },
        { "role": "assistant", "content": "Patched chat.rs." },
        { "role": "user", "content": "Now run tests." }
    ]);

    let resp: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "hybrid",
            "keep_recent": 3,
            "model": "openai/gpt-4o",
            "summarizer_model": "openai/gpt-4o-mini",
            "session_id": "sess-comp",
            "messages": messages,
        }))
        .await
        .assert_ok()
        .json();

    assert_eq!(resp["compressed"], json!(true));
    assert_eq!(resp["strategy"], json!("llm_summary"));
    assert_eq!(resp["stats"]["original_messages"], json!(10));
    assert!(resp["stats"]["compacted_messages"].as_u64().unwrap() > 0);
    assert!(resp["stats"]["compressed_messages"].as_u64().unwrap() < 10);

    let chk_id = resp["checkpoint_id"].as_str().unwrap();
    let chk: Value = app
        .get(format!("/api/v2/checkpoints/{chk_id}"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .json();
    assert_eq!(chk["messages"].as_array().unwrap().len(), 10);

    let models = seen_models.lock().await;
    assert_eq!(models.as_slice(), &["gpt-4o-mini".to_string()]);

    let out = resp["messages"].as_array().unwrap();
    assert_eq!(out[0]["role"], json!("system"));
    assert_eq!(out[0]["content"], json!("Always answer concisely."));
    assert!(
        out[1]["content"]
            .as_str()
            .unwrap()
            .contains("Summary: user edited chat.rs and fixed EOF.")
    );
    // Tool pair must stay intact after summary.
    let tool_pos = out.iter().position(|m| m["role"] == "tool").unwrap();
    assert!(
        out[tool_pos - 1].get("tool_calls").is_some(),
        "tool message must keep its preceding assistant tool_calls turn: {out:?}"
    );
}

#[laravel::test]
async fn hybrid_compress_falls_back_to_deterministic_pruning_when_llm_fails_and_strict_llm_returns_502(
    app: Application,
) {
    let base = start_mock_handler(|_| async move {
        AxumResponse::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "error": { "message": "upstream down" } }).to_string(),
            ))
            .unwrap()
    })
    .await;

    seed_openai(&base).await;
    let key = seed_key().await;
    let auth = format!("Bearer {key}");

    let messages = json!([
        { "role": "system", "content": "System prompt" },
        { "role": "user", "content": "Old question 1" },
        { "role": "assistant", "content": "Old answer 1" },
        { "role": "user", "content": "Old question 2" },
        { "role": "assistant", "content": "Old answer 2" },
        { "role": "user", "content": "Latest question" }
    ]);

    let hybrid: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "hybrid",
            "keep_recent": 2,
            "summarizer_model": "openai/gpt-4o-mini",
            "messages": messages,
        }))
        .await
        .assert_ok()
        .json();
    assert_eq!(hybrid["compressed"], json!(true));
    assert_eq!(hybrid["strategy"], json!("deterministic_fallback"));
    assert!(
        hybrid["fallback_reason"]
            .as_str()
            .is_some_and(|s| s.contains("upstream down")),
        "{hybrid}"
    );
    assert!(hybrid["checkpoint_id"].as_str().is_some());
    let out = hybrid["messages"].as_array().unwrap();
    assert_eq!(out[0]["role"], json!("system"));
    assert!(out[1]["content"].as_str().unwrap().contains("Compacted"));
    assert_eq!(out.last().unwrap()["content"], json!("Latest question"));

    let strict: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "llm",
            "keep_recent": 2,
            "summarizer_model": "openai/gpt-4o-mini",
            "messages": messages,
        }))
        .await
        .assert_status(502)
        .json();
    assert_eq!(strict["error"]["code"], json!("compression_failed"));
    assert!(strict["error"]["checkpoint_id"].as_str().is_some());
}

#[laravel::test]
async fn prune_strategy_noop_threshold_existing_checkpoint_reuse_and_settings_compression_model(app: Application) {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = calls.clone();
    let base = start_mock_handler(move |_| {
        let calls_srv = calls_srv.clone();
        async move {
            calls_srv.fetch_add(1, Ordering::SeqCst);
            openai_ok("Settings model summary.")
        }
    })
    .await;

    seed_openai(&base).await;
    let key = seed_key().await;
    let auth = format!("Bearer {key}");

    let big_tool = "x".repeat(1200);
    let messages = json!([
        { "role": "system", "content": "Sys" },
        { "role": "user", "content": "Old 1" },
        { "role": "assistant", "content": "Old 2" },
        { "role": "assistant", "content": [{ "type": "tool_use", "id": "tu_1", "name": "read", "input": {} }] },
        { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "tu_1", "content": big_tool }] },
        { "role": "user", "content": "Recent" }
    ]);

    let pruned: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "prune",
            "keep_recent": 2,
            "max_tool_chars": 200,
            "messages": messages,
        }))
        .await
        .assert_ok()
        .json();
    assert_eq!(pruned["compressed"], json!(true));
    assert_eq!(pruned["strategy"], json!("deterministic_prune"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let pruned_msgs = pruned["messages"].as_array().unwrap();
    let tool_res_pos = pruned_msgs
        .iter()
        .position(|m| {
            m.get("content")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().any(|b| b["type"] == "tool_result"))
        })
        .unwrap();
    assert_eq!(
        pruned_msgs[tool_res_pos - 1]["content"][0]["type"],
        json!("tool_use"),
        "Claude tool_use/tool_result pair must remain intact"
    );
    assert!(
        pruned_msgs[tool_res_pos]["content"][0]["content"]
            .as_str()
            .unwrap()
            .contains("RTK truncated"),
        "oversized tool output must be trimmed"
    );

    // Noop threshold check.
    let noop: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "target_tokens": 999999,
            "messages": messages,
        }))
        .await
        .assert_ok()
        .json();
    assert_eq!(noop["compressed"], json!(false));
    assert_eq!(noop["strategy"], json!("noop"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Existing checkpoint reuse + settings compressionModel.
    app::services::storage::settings::write(&json!({
        "compressionModel": "openai/gpt-4o-mini",
    }))
    .await
    .unwrap();
    let existing_chk: Value = app
        .post("/api/v2/checkpoints")
        .header("authorization", &auth)
        .json(json!({ "messages": messages }))
        .await
        .assert_ok()
        .json();
    let existing_id = existing_chk["id"].as_str().unwrap();

    let reused: Value = app
        .post("/api/v1/context/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "hybrid",
            "keep_recent": 2,
            "checkpoint_id": existing_id,
            "messages": messages,
        }))
        .await
        .assert_ok()
        .json();
    assert_eq!(reused["checkpoint_id"], json!(existing_id));
    assert_eq!(reused["strategy"], json!("llm_summary"));
    assert_eq!(reused["summary"], json!("Settings model summary."));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[laravel::test]
async fn compress_supports_responses_input_and_gemini_contents_preserving_tool_pairs(app: Application) {
    let key = seed_key().await;
    let auth = format!("Bearer {key}");

    let responses_input = json!([
        { "role": "system", "content": "Resp sys" },
        { "role": "user", "content": "Old 1" },
        { "role": "assistant", "content": "Old 2" },
        { "type": "function_call", "call_id": "c1", "name": "lookup", "arguments": "{}" },
        { "type": "function_call_output", "call_id": "c1", "output": "lookup result" },
        { "role": "user", "content": "Final" }
    ]);
    let r_resp: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "prune",
            "keep_recent": 2,
            "input": responses_input,
        }))
        .await
        .assert_ok()
        .json();
    let r_out = r_resp["input"].as_array().unwrap();
    assert_eq!(r_out[0]["role"], json!("system"));
    let fc_out_pos = r_out.iter().position(|i| i["type"] == "function_call_output").unwrap();
    assert_eq!(r_out[fc_out_pos - 1]["type"], json!("function_call"));

    let gemini_contents = json!([
        { "role": "user", "parts": [{ "text": "Old gem 1" }] },
        { "role": "model", "parts": [{ "text": "Old gem 2" }] },
        { "role": "model", "parts": [{ "functionCall": { "name": "gem_tool", "args": {} } }] },
        { "role": "user", "parts": [{ "functionResponse": { "name": "gem_tool", "response": { "ok": true } } }] },
        { "role": "user", "parts": [{ "text": "Final gem" }] }
    ]);
    let g_resp: Value = app
        .post("/api/v1/compress")
        .header("authorization", &auth)
        .json(json!({
            "strategy": "prune",
            "keep_recent": 2,
            "contents": gemini_contents,
        }))
        .await
        .assert_ok()
        .json();
    let g_out = g_resp["contents"].as_array().unwrap();
    let fr_pos = g_out
        .iter()
        .position(|i| i["parts"][0].get("functionResponse").is_some())
        .unwrap();
    assert!(g_out[fr_pos - 1]["parts"][0].get("functionCall").is_some());
}
