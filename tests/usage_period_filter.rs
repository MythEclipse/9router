use chrono::{Duration, SecondsFormat, Utc};
use laravel::db;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app
        .post("/api/auth/login")
        .json(json!({ "password": "123456" }))
        .await;
    response.assert_ok();
    response
}

async fn insert_usage(ts: String, model: &str, status: &str, prompt: i64, cached: i64) {
    let provider = "openai";
    let completion = prompt / 10;
    let cost = (prompt / 100) as f64;
    let latency = prompt;
    let tokens = json!({ "prompt": prompt, "completion": completion, "cached": if cached == 1 { prompt } else { 0 } }).to_string();
    let req_id = format!("req-{model}-{prompt}");
    db::query!(
        "INSERT INTO usageHistory (timestamp, provider, model, endpoint, promptTokens, completionTokens, cost, status, tokens, requestId, latencyMs, cached) VALUES ({ts}, {provider}, {model}, '/v1/chat/completions', {prompt}, {completion}, {cost}, {status}, {tokens}, {req_id}, {latency}, {cached})"
    )
    .insert()
    .await
    .unwrap();
}

fn fmt_ts(dt: chrono::DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[laravel::test]
async fn usage_endpoints_filter_by_period(app: Application) {
    let session = login(&app).await;

    let now = Utc::now();
    // 1. Inside today (10 seconds after UTC midnight or now, guaranteed <= now & >= today midnight)
    let ts_today = fmt_ts(now - Duration::seconds(1));
    // 2. 3 days ago (in 7d, 30d, 60d, all; NOT in today/24h)
    let ts_3d = fmt_ts(now - Duration::days(3));
    // 3. 15 days ago (in 30d, 60d, all; NOT in today/24h/7d)
    let ts_15d = fmt_ts(now - Duration::days(15));
    // 4. 45 days ago (in 60d, all; NOT in today/24h/7d/30d)
    let ts_45d = fmt_ts(now - Duration::days(45));
    // 5. 90 days ago (only in all)
    let ts_90d = fmt_ts(now - Duration::days(90));

    insert_usage(ts_today, "m-today", "success", 100, 1).await;
    insert_usage(ts_3d, "m-3d", "error", 200, 0).await;
    insert_usage(ts_15d, "m-15d", "success", 300, 1).await;
    insert_usage(ts_45d, "m-45d", "error", 400, 0).await;
    insert_usage(ts_90d, "m-90d", "success", 500, 0).await;

    for (period, expected_requests) in [
        ("today", 1),
        ("24h", 1),
        ("7d", 2),
        ("30d", 3),
        ("60d", 4),
        ("all", 5),
    ] {
        let stats: Value = app
            .get(format!("/api/usage/stats?period={period}"))
            .with_cookies_from(&session)
            .await
            .assert_ok()
            .json();
        assert_eq!(
            stats["totalRequests"].as_i64(),
            Some(expected_requests),
            "stats totalRequests mismatch for period={period}: {stats}"
        );
        assert_eq!(stats["period"].as_str(), Some(period));

        let lb: Value = app
            .get(format!("/api/usage/leaderboard?period={period}"))
            .with_cookies_from(&session)
            .await
            .assert_ok()
            .json();
        assert_eq!(
            lb["leaderboard"].as_array().map(Vec::len),
            Some(expected_requests as usize),
            "leaderboard count mismatch for period={period}: {lb}"
        );

        let lat: Value = app
            .get(format!("/api/usage/latency?period={period}"))
            .with_cookies_from(&session)
            .await
            .assert_ok()
            .json();
        assert_eq!(
            lat["count"].as_i64(),
            Some(expected_requests),
            "latency count mismatch for period={period}: {lat}"
        );

        let chart: Value = app
            .get(format!("/api/usage/chart?period={period}"))
            .with_cookies_from(&session)
            .await
            .assert_ok()
            .json();
        let chart_reqs: i64 = chart
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["requests"].as_i64())
            .sum();
        assert_eq!(
            chart_reqs, expected_requests,
            "chart summed requests mismatch for period={period}: {chart}"
        );
    }

    let errors_today: Value = app
        .get("/api/usage/errors?period=today")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(errors_today["errors"].as_i64(), Some(0));

    let errors_7d: Value = app
        .get("/api/usage/errors?period=7d")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(errors_7d["errors"].as_i64(), Some(1));

    let errors_all: Value = app
        .get("/api/usage/errors?period=all")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(errors_all["errors"].as_i64(), Some(2));

    let savings_today: Value = app
        .get("/api/usage/token-savings?period=today")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(savings_today["cachedRequests"].as_i64(), Some(1));

    let savings_all: Value = app
        .get("/api/usage/token-savings?period=all")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(savings_all["cachedRequests"].as_i64(), Some(2));
}
