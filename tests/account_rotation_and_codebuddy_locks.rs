use laravel::testing::prelude::*;
use serde_json::json;

#[test]
fn codebuddy_free_credits_and_error_parser_handle_all_shapes() {
    use app::services::gateway::account_rotation::{
        is_codebuddy_free_credits, is_codebuddy_free_model_from_file, parse_codebuddy_error,
    };

    assert!(is_codebuddy_free_credits("x0.00 credits"));
    assert!(is_codebuddy_free_credits("0 credits"));
    assert!(!is_codebuddy_free_credits("x0.79 credits"));
    assert!(!is_codebuddy_free_credits(""));

    let tmp_dir = std::env::temp_dir().join("cb-catalogue-test");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let prod_path = tmp_dir.join("product.json");
    std::fs::write(
        &prod_path,
        json!({
            "models": [
                { "id": "deepseek-v4.1-flash", "credits": "x0.00 credits" },
                { "id": "glm-5.2", "credits": "x0.79 credits" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    assert!(is_codebuddy_free_model_from_file("deepseek-v4.1-flash", &prod_path));
    assert!(is_codebuddy_free_model_from_file(
        "cbai/DEEPSEEK-V4.1-FLASH",
        &prod_path
    ));
    assert!(!is_codebuddy_free_model_from_file("glm-5.2", &prod_path));
    assert!(!is_codebuddy_free_model_from_file("unknown-model", &prod_path));

    // Direct JSON 6004 with exact reset instant in UTC+8
    let p1 = parse_codebuddy_error(
        r#"{"code": 6004, "msg": "usage exceeds frequency limit, your usage will reset at 2099-12-12 21:49:50 UTC+8"}"#,
    )
    .expect("parse direct JSON 6004");
    assert_eq!(p1.status, 429);
    assert!(p1.is_frequency_limit);
    assert!(p1.resets_at_ms.is_some());
    let expected_ms = chrono::DateTime::parse_from_rfc3339("2099-12-12T13:49:50Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(p1.resets_at_ms, Some(expected_ms));

    // SSE data: frame
    let p2 = parse_codebuddy_error(
        "data: {\"code\":6004,\"msg\":\"usage exceeds frequency limit, reset at 2099-12-12 21:49:50 UTC+8\"}\n\n",
    )
    .expect("parse SSE 6004");
    assert_eq!(p2.status, 429);
    assert_eq!(p2.resets_at_ms, Some(expected_ms));

    // Bare prefixed sentence
    let p3 = parse_codebuddy_error(
        "[429]: usage exceeds frequency limit, your usage will reset at 2099-12-12 21:49:50 UTC+8",
    )
    .expect("parse bare prefixed 429");
    assert_eq!(p3.status, 429);
    assert!(!p3.message.starts_with("[429]: "));
    assert_eq!(p3.resets_at_ms, Some(expected_ms));

    // Auth/license error 14015 -> 403
    let p4 = parse_codebuddy_error(r#"{"code": 14015, "msg": "license invalid"}"#).expect("parse 14015");
    assert_eq!(p4.status, 403);
    assert!(!p4.is_frequency_limit);
}

#[laravel::test]
async fn round_robin_rotates_sequentially_and_wraps_after_last(_app: Application) {
    use app::services::gateway::account_rotation::{reset_rotation_cursors, select_ordered_connections};
    use app::services::storage::{providers, settings};

    reset_rotation_cursors();
    settings::write(&json!({
        "fallbackStrategy": "round-robin",
        "stickyRoundRobinLimit": 1,
    }))
    .await
    .unwrap();

    for (id, prio) in [("acc-1", 1), ("acc-2", 2), ("acc-3", 3)] {
        providers::create(&json!({
            "id": id,
            "provider": "openai",
            "authType": "apikey",
            "apiKey": "sk-test",
            "priority": prio,
            "isActive": true,
        }))
        .await
        .unwrap();
    }

    let mut picked = Vec::new();
    for _ in 0..6 {
        let sel = select_ordered_connections("openai", "openai", Some("gpt-4o-mini")).await;
        assert!(sel.all_locked_retry_after.is_none());
        picked.push(sel.connections[0]["id"].as_str().unwrap().to_string());
    }
    assert_eq!(
        picked,
        vec!["acc-1", "acc-2", "acc-3", "acc-1", "acc-2", "acc-3"],
        "round-robin must advance 1->2->3 and only wrap back to 1 after all accounts"
    );
}

#[laravel::test]
async fn fill_first_advances_on_lock_and_stops_when_all_locked(_app: Application) {
    use app::services::gateway::account_rotation::{
        mark_account_unavailable, reset_rotation_cursors, select_ordered_connections,
    };
    use app::services::storage::{providers, settings};

    reset_rotation_cursors();
    settings::write(&json!({
        "fallbackStrategy": "fill-first",
    }))
    .await
    .unwrap();

    let mut conns = Vec::new();
    for (id, prio) in [("ff-1", 1), ("ff-2", 2), ("ff-3", 3)] {
        let c = providers::create(&json!({
            "id": id,
            "provider": "anthropic",
            "authType": "apikey",
            "apiKey": "sk-test",
            "priority": prio,
            "isActive": true,
        }))
        .await
        .unwrap();
        conns.push(c);
    }

    // Initially picks ff-1
    let s1 = select_ordered_connections("anthropic", "anthropic", Some("claude-sonnet")).await;
    assert_eq!(s1.connections[0]["id"], json!("ff-1"));

    // Lock ff-1 -> next selection must start at ff-2
    mark_account_unavailable(&conns[0], 429, "rate limit", "anthropic", Some("claude-sonnet"), None).await;
    let s2 = select_ordered_connections("anthropic", "anthropic", Some("claude-sonnet")).await;
    assert_eq!(s2.connections[0]["id"], json!("ff-2"));

    // Lock ff-2 -> next selection must start at ff-3
    mark_account_unavailable(&conns[1], 429, "rate limit", "anthropic", Some("claude-sonnet"), None).await;
    let s3 = select_ordered_connections("anthropic", "anthropic", Some("claude-sonnet")).await;
    assert_eq!(s3.connections[0]["id"], json!("ff-3"));

    // Lock ff-3 -> all locked, returns retry_after and empty connections
    mark_account_unavailable(&conns[2], 429, "rate limit", "anthropic", Some("claude-sonnet"), None).await;
    let s4 = select_ordered_connections("anthropic", "anthropic", Some("claude-sonnet")).await;
    assert!(s4.connections.is_empty());
    assert!(s4.all_locked_retry_after.is_some());
}

#[laravel::test]
async fn codebuddy_two_tier_locks_separate_free_and_paid_credits(_app: Application) {
    use app::services::gateway::account_rotation::{
        MODEL_LOCK_CODEBUDDY_FREE, MODEL_LOCK_CODEBUDDY_PAID, clear_quota_observations, is_conn_locked_for_request,
        mark_account_unavailable, prime_quota_observation,
    };
    use app::services::storage::providers;

    // Point CodeBuddy vendor catalogue at a controlled fixture.
    let tmp_dir = std::env::temp_dir().join("cb-two-tier-test");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let prod_path = tmp_dir.join("product.json");
    std::fs::write(
        &prod_path,
        json!({
            "models": [
                { "id": "deepseek-v4.1-flash", "credits": "x0.00 credits" },
                { "id": "glm-5.2", "credits": "x0.79 credits" }
            ]
        })
        .to_string(),
    )
    .unwrap();
    unsafe {
        std::env::set_var("ACC_PRODUCT_CONFIG_PATH", &prod_path);
    }
    clear_quota_observations();

    let acc = providers::create(&json!({
        "id": "cb-tier-acc",
        "provider": "codebuddy-intl",
        "authType": "oauth",
        "accessToken": "cb-tok",
        "isActive": true,
    }))
    .await
    .unwrap();

    // Frequency limit 6004 on paid model persists NO lock
    let paid_freq = mark_account_unavailable(
        &acc,
        429,
        "usage exceeds frequency limit",
        "codebuddy-intl",
        Some("glm-5.2"),
        None,
    )
    .await;
    assert!(paid_freq.should_fallback);
    assert_eq!(paid_freq.cooldown_ms, 0);

    // Frequency limit 6004 on free model locks ONLY free tier, leaving paid glm-5.2 usable
    let reset_ms = chrono::DateTime::parse_from_rfc3339("2099-12-12T13:49:50Z")
        .unwrap()
        .timestamp_millis();
    mark_account_unavailable(
        &acc,
        429,
        "usage exceeds frequency limit, reset at 2099-12-12 21:49:50 UTC+8",
        "codebuddy-intl",
        Some("deepseek-v4.1-flash"),
        Some(reset_ms),
    )
    .await;
    let updated = providers::get("cb-tier-acc").await.unwrap().unwrap();
    assert!(updated.get(MODEL_LOCK_CODEBUDDY_FREE).is_some());
    assert!(updated.get(MODEL_LOCK_CODEBUDDY_PAID).is_none());
    assert_ne!(updated.get("testStatus").and_then(|v| v.as_str()), Some("unavailable"));
    assert!(is_conn_locked_for_request(
        "codebuddy-intl",
        &updated,
        Some("deepseek-v4.1-flash")
    ));
    assert!(!is_conn_locked_for_request("codebuddy-intl", &updated, Some("glm-5.2")));

    // Pooled credit quota > 5% (refill 100/500 = 20%, bonus 50/50 = 0%) keeps paid glm-5.2 usable
    prime_quota_observation(
        "cb-tier-acc",
        "codebuddy-intl",
        &json!({
            "Monthly": { "used": 400.0, "total": 500.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true },
            "Bonus Pack 1": { "used": 50.0, "total": 50.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true }
        }),
    );
    assert!(!is_conn_locked_for_request("codebuddy-intl", &updated, Some("glm-5.2")));

    // Pooled credit quota < 5% (combined 10/550 = 1.8%) blocks paid glm-5.2
    prime_quota_observation(
        "cb-tier-acc",
        "codebuddy-intl",
        &json!({
            "Monthly": { "used": 490.0, "total": 500.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true },
            "Bonus Pack 1": { "used": 50.0, "total": 50.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true }
        }),
    );
    assert!(is_conn_locked_for_request("codebuddy-intl", &updated, Some("glm-5.2")));

    // Zero-total empty bonus pack must not poison pooled calculation
    prime_quota_observation(
        "cb-tier-acc",
        "codebuddy-intl",
        &json!({
            "Monthly": { "used": 495.0, "total": 500.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true },
            "Bonus Pack 1": { "used": 0.0, "total": 0.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true }
        }),
    );
    assert!(is_conn_locked_for_request("codebuddy-intl", &updated, Some("glm-5.2")));

    // sync_codebuddy_paid_lock persists modelLock___codebuddy_paid when < 5%
    app::services::gateway::account_rotation::sync_codebuddy_paid_lock("cb-tier-acc", "codebuddy-intl").await;
    let synced_low = providers::get("cb-tier-acc").await.unwrap().unwrap();
    assert!(synced_low.get(MODEL_LOCK_CODEBUDDY_PAID).is_some());

    // Missing resetAt with < 5% remaining still persists a fallback paid lock
    prime_quota_observation(
        "cb-tier-acc",
        "codebuddy-intl",
        &json!({
            "Monthly": { "used": 490.0, "total": 500.0, "pooled": true }
        }),
    );
    app::services::gateway::account_rotation::sync_codebuddy_paid_lock("cb-tier-acc", "codebuddy-intl").await;
    let synced_no_reset = providers::get("cb-tier-acc").await.unwrap().unwrap();
    assert!(synced_no_reset.get(MODEL_LOCK_CODEBUDDY_PAID).is_some());
    assert!(is_conn_locked_for_request("codebuddy-intl", &synced_no_reset, Some("glm-5.2")));

    // sync_codebuddy_paid_lock clears modelLock___codebuddy_paid when >= 5%
    prime_quota_observation(
        "cb-tier-acc",
        "codebuddy-intl",
        &json!({
            "Monthly": { "used": 100.0, "total": 500.0, "resetAt": "2099-12-01T00:00:00Z", "pooled": true }
        }),
    );
    app::services::gateway::account_rotation::sync_codebuddy_paid_lock("cb-tier-acc", "codebuddy-intl").await;
    let synced_ok = providers::get("cb-tier-acc").await.unwrap().unwrap();
    assert!(synced_ok.get(MODEL_LOCK_CODEBUDDY_PAID).is_none_or(|v| v.is_null()));

    // Paid-model credit error (402 insufficient credit) invalidates stale cache and locks paid tier
    mark_account_unavailable(
        &synced_ok,
        402,
        "insufficient credit balance",
        "codebuddy-intl",
        Some("glm-5.2"),
        Some(reset_ms),
    )
    .await;
    let paid_locked = providers::get("cb-tier-acc").await.unwrap().unwrap();
    assert!(paid_locked.get(MODEL_LOCK_CODEBUDDY_PAID).is_some());
    assert!(is_conn_locked_for_request("codebuddy-intl", &paid_locked, Some("glm-5.2")));

    unsafe {
        std::env::remove_var("ACC_PRODUCT_CONFIG_PATH");
    }
}

#[laravel::test]
async fn nvidia_provider_never_locks_account(_app: Application) {
    use app::services::gateway::account_rotation::{
        MODEL_LOCK_ALL, is_conn_locked_for_request, mark_account_unavailable, reset_rotation_cursors,
        select_ordered_connections,
    };
    use app::services::storage::providers;

    reset_rotation_cursors();

    let conn = providers::create(&json!({
        "id": "nvidia-acc-1",
        "provider": "nvidia",
        "name": "NVIDIA 1",
        "authType": "apikey",
        "apiKey": "nvapi-test",
        "isActive": true,
        "priority": 1,
    }))
    .await
    .unwrap();

    for (status, msg) in [
        (429, "rate limit exceeded"),
        (401, "invalid api key"),
        (500, "internal server error"),
    ] {
        let decision = mark_account_unavailable(
            &conn,
            status,
            msg,
            "nvidia",
            Some("meta/llama-3.3-70b-instruct"),
            None,
        )
        .await;
        assert!(decision.should_fallback);
        assert_eq!(decision.cooldown_ms, 0);
    }

    let after = providers::get("nvidia-acc-1").await.unwrap().unwrap();
    assert!(after.get("modelLock_meta/llama-3.3-70b-instruct").is_none());
    assert!(after.get(MODEL_LOCK_ALL).is_none());
    assert_ne!(after.get("testStatus").and_then(|v| v.as_str()), Some("unavailable"));
    assert_eq!(after.get("rateLimitCount").and_then(|v| v.as_i64()).unwrap_or(0), 0);

    // Even if a stale lock exists on the stored row, nvidia must not be treated as locked.
    let future = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    providers::update(
        "nvidia-acc-1",
        &json!({
            "modelLock_meta/llama-3.3-70b-instruct": future,
            MODEL_LOCK_ALL: future,
        }),
    )
    .await
    .unwrap();
    let stale_locked = providers::get("nvidia-acc-1").await.unwrap().unwrap();
    assert!(!is_conn_locked_for_request(
        "nvidia",
        &stale_locked,
        Some("meta/llama-3.3-70b-instruct")
    ));

    let sel = select_ordered_connections("nvidia", "nvidia", Some("meta/llama-3.3-70b-instruct")).await;
    assert_eq!(sel.connections.len(), 1);
    assert!(sel.all_locked_retry_after.is_none());
}

#[laravel::test]
async fn kiro_and_other_providers_skip_below_five_percent_quota_and_lock_monthly_402(_app: Application) {
    use app::services::gateway::account_rotation::{
        clear_quota_observations, is_conn_locked_for_request, mark_account_unavailable, prime_quota_observation,
        reset_rotation_cursors, select_ordered_connections,
    };
    use app::services::storage::providers;

    reset_rotation_cursors();
    clear_quota_observations();

    let kiro_low = providers::create(&json!({
        "id": "kiro-acc-low",
        "provider": "kiro",
        "name": "kiro-low",
        "authType": "oauth",
        "accessToken": "tok-low",
        "isActive": true,
        "priority": 1,
    }))
    .await
    .unwrap();

    let kiro_ok = providers::create(&json!({
        "id": "kiro-acc-ok",
        "provider": "kiro",
        "name": "kiro-ok",
        "authType": "oauth",
        "accessToken": "tok-ok",
        "isActive": true,
        "priority": 2,
    }))
    .await
    .unwrap();

    // 4% remaining (2/50) without resetAt -> still skipped (< 5%)
    prime_quota_observation(
        "kiro-acc-low",
        "kiro",
        &json!({
            "agentic_request": { "used": 48.0, "total": 50.0, "unlimited": false, "pooled": true }
        }),
    );
    // 10% remaining (5/50) -> usable (>= 5%)
    prime_quota_observation(
        "kiro-acc-ok",
        "kiro",
        &json!({
            "agentic_request": { "used": 50.0, "total": 50.0, "unlimited": false, "pooled": true },
            "agentic_request_freetrial": { "used": 450.0, "total": 500.0, "resetAt": "2099-12-01T00:00:00Z", "unlimited": false, "pooled": true }
        }),
    );

    assert!(is_conn_locked_for_request(
        "kiro",
        &kiro_low,
        Some("qwen3-coder-next")
    ));
    assert!(!is_conn_locked_for_request(
        "kiro",
        &kiro_ok,
        Some("qwen3-coder-next")
    ));

    let sel = select_ordered_connections("kiro", "kiro", Some("qwen3-coder-next")).await;
    assert_eq!(sel.connections.len(), 1);
    assert_eq!(sel.connections[0]["id"], json!("kiro-acc-ok"));

    // Other providers (e.g. claude) also skip below 5%
    let claude_low = providers::create(&json!({
        "id": "claude-acc-low",
        "provider": "claude",
        "name": "claude-low",
        "authType": "oauth",
        "accessToken": "tok-c",
        "isActive": true,
    }))
    .await
    .unwrap();
    prime_quota_observation(
        "claude-acc-low",
        "claude",
        &json!({
            "five_hour": { "remainingPercentage": 3.5, "resetAt": "2099-12-01T00:00:00Z", "unlimited": false }
        }),
    );
    assert!(is_conn_locked_for_request(
        "claude",
        &claude_low,
        Some("claude-sonnet-4-5")
    ));

    // Kiro 402 MONTHLY_REQUEST_COUNT uses 30m cooldown instead of 2m auth cooldown
    let decision = mark_account_unavailable(
        &kiro_ok,
        402,
        r#"{"message":"You have reached the limit.","reason":"MONTHLY_REQUEST_COUNT"}"#,
        "kiro",
        Some("qwen3-coder-next"),
        None,
    )
    .await;
    assert!(decision.should_fallback);
    assert_eq!(decision.cooldown_ms, 30 * 60 * 1000);
}
