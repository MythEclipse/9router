use app::services::gateway::chat::compress_tool_outputs;
use serde_json::json;

#[test]
fn rtk_truncates_large_tool_outputs_and_keeps_small_ones() {
    let long = "x".repeat(500);
    let mut body = json!({
        "model": "openai/gpt-4o-mini",
        "messages": [
            { "role": "user", "content": long.clone() },
            { "role": "tool", "content": long.clone() },
            { "role": "assistant", "content": [
                { "type": "tool_result", "tool_use_id": "t1", "content": "y".repeat(400) }
            ]},
            { "role": "tool", "content": "short" }
        ]
    });
    compress_tool_outputs(&mut body, 200);
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["content"], json!(long), "user content is untouched");
    let truncated = messages[1]["content"].as_str().unwrap();
    assert!(truncated.contains("RTK truncated"));
    assert!(truncated.len() < 260);
    let block = messages[2]["content"][0]["content"].as_str().unwrap();
    assert!(block.contains("RTK truncated"));
    assert_eq!(messages[3]["content"], json!("short"));
}
