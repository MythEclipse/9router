use app::services::gateway::chat::{
    DEEPAI_CODE_CONTEXT_BUDGET, DEEPAI_CODE_LANE, apply_deepai_code_headers, check_deepai_code_context_fits,
    estimate_deepai_code_tokens, prepare_deepai_code_body,
};
use app::services::quota::providers_ext::{fetch_deepai_code_from_url, parse_deepai_code_usage_response};
use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::json;

#[test]
fn deepai_code_headers_set_required_lane_and_device_ids() {
    let mut headers = reqwest::header::HeaderMap::new();
    apply_deepai_code_headers(&mut headers);

    assert_eq!(
        headers.get("x-deepai-code-theos").and_then(|v| v.to_str().ok()),
        Some(DEEPAI_CODE_LANE)
    );
    let machine = headers
        .get("x-deepai-code-machine")
        .and_then(|v| v.to_str().ok())
        .expect("x-deepai-code-machine");
    assert_eq!(machine.len(), 64);
    assert!(machine.chars().all(|c| c.is_ascii_hexdigit()));

    let instance = headers
        .get("x-deepai-code-instance")
        .and_then(|v| v.to_str().ok())
        .expect("x-deepai-code-instance");
    assert_eq!(instance.len(), 32);

    let session = headers
        .get("x-session-affinity")
        .and_then(|v| v.to_str().ok())
        .expect("x-session-affinity");
    assert!(session.starts_with("ses_"));
    assert_eq!(
        headers.get("user-agent").and_then(|v| v.to_str().ok()),
        Some("9router/1.0")
    );
}

#[test]
fn deepai_code_body_shaper_ensures_system_and_instructions() {
    let mut chat = json!({
        "model": "glm-5.3-flash",
        "messages": [{ "role": "user", "content": "hi" }]
    });
    prepare_deepai_code_body(&mut chat);
    assert_eq!(chat["messages"][0]["role"], "system");
    assert_eq!(chat["messages"][1]["role"], "user");

    let mut with_dev = json!({
        "model": "deepseek-v4.1-flash",
        "messages": [
            { "role": "developer", "content": "keep me" },
            { "role": "user", "content": "hi" },
            { "role": "assistant", "content": null, "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "f", "arguments": "{}" } }] }
        ],
        "tools": [
            { "type": "function", "strict": true, "function": { "name": "f", "strict": true, "parameters": {} } }
        ]
    });
    prepare_deepai_code_body(&mut with_dev);
    assert_eq!(with_dev["messages"].as_array().unwrap().len(), 3);
    assert_eq!(with_dev["messages"][0]["role"], "system");
    assert_eq!(with_dev["messages"][2]["reasoning_content"], "");
    assert!(with_dev["tools"][0].get("strict").is_none());
    assert!(with_dev["tools"][0]["function"].get("strict").is_none());

    let mut responses = json!({
        "model": "gpt-6-astra",
        "input": "hello",
        "instructions": "   "
    });
    prepare_deepai_code_body(&mut responses);
    assert_eq!(responses["instructions"], "You are DeepAI Code.");

    let mut responses_ok = json!({
        "model": "gpt-6-astra",
        "input": "hello",
        "instructions": "custom"
    });
    prepare_deepai_code_body(&mut responses_ok);
    assert_eq!(responses_ok["instructions"], "custom");
}

#[test]
fn deepai_code_usage_parser_handles_strings_and_empty_allowance() {
    let ok = parse_deepai_code_usage_response(&json!({
        "enabled": true,
        "balance": "75.00000",
        "granted": "100.00000",
        "refresh_at": "2026-12-28T00:00:00Z",
        "lane_version": 6
    }));
    assert_eq!(ok["plan"], "DeepAI Code");
    assert_eq!(ok["quotas"]["Daily Theos"]["used"], 25.0);
    assert_eq!(ok["quotas"]["Daily Theos"]["total"], 100.0);
    assert_eq!(ok["quotas"]["Daily Theos"]["remaining"], 75.0);
    assert_eq!(ok["quotas"]["Daily Theos"]["remainingPercentage"], 75);
    assert_eq!(ok["quotas"]["Daily Theos"]["unit"], "Theos");

    let disabled = parse_deepai_code_usage_response(&json!({ "enabled": false }));
    assert!(disabled["message"].as_str().unwrap().contains("not enabled"));

    let zero =
        parse_deepai_code_usage_response(&json!({ "enabled": true, "balance": "0.00000", "granted": "0.00000" }));
    assert!(zero["message"].as_str().unwrap().contains("no daily allowance"));
}

async fn mock_theos_ok(headers: HeaderMap) -> impl IntoResponse {
    assert_eq!(
        headers.get("api-key").and_then(|v| v.to_str().ok()),
        Some("uuid-test-key")
    );
    assert_eq!(
        headers.get("x-deepai-code-theos").and_then(|v| v.to_str().ok()),
        Some(DEEPAI_CODE_LANE)
    );
    (
        StatusCode::OK,
        axum::Json(json!({
            "enabled": true,
            "balance": "80.00000",
            "granted": "100.00000",
            "refresh_at": "2026-12-28T00:00:00Z"
        })),
    )
}

async fn mock_theos_403() -> impl IntoResponse {
    (StatusCode::FORBIDDEN, "Free daily Theos are not available right now.")
}

#[tokio::test]
async fn deepai_code_usage_fetcher_sends_headers_and_handles_403() {
    let app = Router::new()
        .route("/theos", get(mock_theos_ok))
        .route("/403", get(mock_theos_403));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = app::services::gateway::proxy::RelayClient::default();
    let conn = json!({ "apiKey": "uuid-test-key" });

    let (status, body) = fetch_deepai_code_from_url(&client, &format!("http://{addr}/theos"), &conn)
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["quotas"]["Daily Theos"]["remainingPercentage"], 80);

    let (status, body) = fetch_deepai_code_from_url(&client, &format!("http://{addr}/403"), &conn)
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("no Theos allowance available")
    );
}

#[test]
fn deepai_code_context_guard_enforces_50k_budget() {
    let ok = json!({
        "model": "glm-5.3-flash",
        "messages": [{ "role": "user", "content": "a".repeat(1000) }]
    });
    assert!(estimate_deepai_code_tokens(&ok) < DEEPAI_CODE_CONTEXT_BUDGET);
    assert!(check_deepai_code_context_fits(&ok).is_ok());

    let too_big = json!({
        "model": "glm-5.3-flash",
        "messages": [{ "role": "user", "content": "a".repeat(210_000) }]
    });
    assert!(estimate_deepai_code_tokens(&too_big) > DEEPAI_CODE_CONTEXT_BUDGET);
    let err = check_deepai_code_context_fits(&too_big).unwrap_err();
    assert!(err.contains("only answers up to 50000"));
}
