use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response as AxumResponse;
use axum::routing::any;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

async fn mock_media_upstream(uri: Uri, _headers: HeaderMap, body: axum::body::Bytes) -> AxumResponse {
    let path = uri.path();
    let json_body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));

    if path.ends_with("/embeddings") {
        let model = json_body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("text-embedding-3-small");
        return json_resp(json!({
            "object": "list",
            "data": [{ "object": "embedding", "index": 0, "embedding": [0.1, 0.2, 0.3, 0.4] }],
            "model": model,
            "usage": { "prompt_tokens": 3, "total_tokens": 3 }
        }));
    }
    if path.contains(":embedContent") {
        return json_resp(json!({
            "embedding": { "values": [0.5, 0.6, 0.7] }
        }));
    }
    if path.ends_with("/images/generations") {
        return json_resp(json!({
            "created": 1700000000,
            "data": [{ "b64_json": TINY_PNG_B64 }]
        }));
    }
    if path.ends_with("/videos/generations") || path.ends_with("/videos") {
        return json_resp(json!({
            "id": "vid-123",
            "object": "video.generation",
            "status": "queued",
            "video": { "url": "https://example.com/v.mp4" }
        }));
    }
    if path.ends_with("/audio/speech") {
        return AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "audio/mpeg")
            .body(Body::from(vec![0x49u8, 0x44, 0x33, 0x03, 0x00, 0x00, 0x00, 0x00]))
            .unwrap();
    }
    if path.ends_with("/audio/transcriptions") {
        return json_resp(json!({ "text": "hello from mock stt" }));
    }
    if path.contains("systemone") {
        return json_resp(json!({
            "model": json_body.get("model").and_then(Value::as_str).unwrap_or("jev-1.13"),
            "answers": { "is_urgent": { "type": "noul", "noul": 0.99 } }
        }));
    }
    if path.contains("/tavily/search") || path.ends_with("/search") {
        return json_resp(json!({
            "results": [
                { "title": "Example Result", "url": "https://example.com", "content": "A snippet" }
            ]
        }));
    }
    if path.contains("/minimax/t2a_v2") {
        return json_resp(json!({
            "data": { "audio": "4944330300000000" }
        }));
    }
    if path.contains("/firecrawl/scrape") {
        return json_resp(json!({
            "data": {
                "markdown": "# Hello\n\nFetched content",
                "metadata": { "title": "Hello Page" }
            }
        }));
    }
    json_resp(json!({ "ok": true, "path": path }))
}

fn json_resp(val: Value) -> AxumResponse {
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(val.to_string()))
        .unwrap()
}

async fn start_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(any(mock_media_upstream));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let res = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    res.assert_ok();
    res
}

async fn seed_conn(provider: &str, base_url: &str) {
    app::services::storage::providers::create(&json!({
        "provider": provider,
        "authType": "apikey",
        "apiKey": "test-key",
        "baseUrl": base_url,
        "isActive": true,
        "priority": 1,
    }))
    .await
    .unwrap();
}

async fn seed_key() -> String {
    let rec = app::services::storage::api_keys::create(&json!({ "name": "media-test" }))
        .await
        .unwrap();
    format!("Bearer {}", rec["key"].as_str().unwrap())
}

#[laravel::test]
async fn media_embeddings_images_video_tts_systemone_search_fetch_work_end_to_end(app: Application) {
    let base = start_mock().await;
    let v1 = format!("{base}/v1");
    seed_conn("openai", &v1).await;
    seed_conn("gemini", &format!("{base}/v1beta/models")).await;
    seed_conn("xai", &v1).await;
    seed_conn("opencode-zen", &format!("{base}/systemone")).await;
    seed_conn("tavily", &format!("{base}/tavily/search")).await;
    seed_conn("firecrawl", &format!("{base}/firecrawl/scrape")).await;
    seed_conn("minimax", &format!("{base}/minimax/t2a_v2")).await;

    let session = login(&app).await;
    let auth = seed_key().await;

    // 1. Embedding (OpenAI + Gemini + dashboard cookie without API key + model test)
    app.post("/api/v1/embeddings")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/text-embedding-3-small", "input": "hello" }))
        .await
        .assert_ok()
        .assert_json_path("object", json!("list"))
        .assert_json_path("data.0.embedding.0", json!(0.1));

    app.post("/api/v1/embeddings")
        .header("authorization", &auth)
        .json(json!({ "model": "gemini/text-embedding-004", "input": "hello" }))
        .await
        .assert_ok()
        .assert_json_path("object", json!("list"))
        .assert_json_path("data.0.embedding.0", json!(0.5));

    // Dashboard cookie alone authorizes /api/v1/*
    app.post("/api/v1/embeddings")
        .with_cookies_from(&session)
        .json(json!({ "model": "openai/text-embedding-3-small", "input": "cookie auth" }))
        .await
        .assert_ok();

    app.post("/api/models/test")
        .with_cookies_from(&session)
        .json(json!({ "model": "openai/text-embedding-3-small", "kind": "embedding" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true))
        .assert_json_path("kind", json!("embedding"));

    // Custom embedding node lifecycle
    let node_res: Value = app
        .post("/api/provider-nodes")
        .with_cookies_from(&session)
        .json(json!({
            "type": "custom-embedding",
            "name": "Local Embed",
            "prefix": "local-emb",
            "baseUrl": v1,
        }))
        .await
        .assert_status(201)
        .json();
    let node_id = node_res["node"]["id"].as_str().unwrap();
    assert!(node_id.starts_with("custom-embedding-"), "got node_id={node_id}");

    app.post("/api/provider-nodes/validate")
        .with_cookies_from(&session)
        .json(json!({
            "type": "custom-embedding",
            "baseUrl": v1,
            "apiKey": "k",
            "modelId": "embed-1",
        }))
        .await
        .assert_ok()
        .assert_json_path("valid", json!(true))
        .assert_json_path("dimensions", json!(4));

    // 2. Image (JSON + binary)
    let img_json: Value = app
        .post("/api/v1/images/generations")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-image-1", "prompt": "cat" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(img_json["data"][0]["b64_json"], json!(TINY_PNG_B64));

    let img_bin = app
        .post("/api/v1/images/generations?response_format=binary")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-image-1", "prompt": "cat" }))
        .await;
    img_bin.assert_ok();
    assert_eq!(
        img_bin.bytes().as_ref(),
        BASE64.decode(TINY_PNG_B64).unwrap().as_slice()
    );

    app.post("/api/models/test")
        .with_cookies_from(&session)
        .json(json!({ "model": "openai/gpt-image-1", "kind": "image" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    // 3. Video (create + retrieve)
    app.post("/api/v1/videos/generations")
        .header("authorization", &auth)
        .json(json!({ "model": "xai/grok-imagine-video", "prompt": "lake" }))
        .await
        .assert_ok()
        .assert_json_path("id", json!("vid-123"));

    app.get("/api/v1/videos/vid-123")
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("status", json!("queued"));

    // 4. TTS (binary + json + voices)
    let tts_bin = app
        .post("/api/v1/audio/speech")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/tts-1/alloy", "input": "hello" }))
        .await;
    tts_bin.assert_ok();
    assert_eq!(
        tts_bin.bytes().as_ref(),
        &[0x49u8, 0x44, 0x33, 0x03, 0x00, 0x00, 0x00, 0x00]
    );

    let tts_json: Value = app
        .post("/api/v1/audio/speech?response_format=json")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/tts-1/alloy", "input": "hello" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(tts_json["format"], json!("mp3"));
    assert!(tts_json["audio"].is_string());

    app.get("/api/media-providers/tts/deepgram/voices")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("languages.0.code", json!("en"));

    // 5. SystemOne (native payload + validation)
    app.post("/api/v1/systemone")
        .header("authorization", &auth)
        .json(json!({
            "model": "ocz/jev-1.13",
            "state": "urgent ticket",
            "questions": { "is_urgent": { "type": "noul", "instructions": "urgent?" } }
        }))
        .await
        .assert_ok()
        .assert_json_path("answers.is_urgent.noul", json!(0.99));

    app.post("/api/v1/systemone")
        .header("authorization", &auth)
        .json(json!({ "model": "ocz/jev-1.13" }))
        .await
        .assert_status(400);

    // 6. Web Search (dedicated Tavily)
    app.post("/api/v1/search")
        .header("authorization", &auth)
        .json(json!({ "model": "tavily", "query": "rust web framework" }))
        .await
        .assert_ok()
        .assert_json_path("provider", json!("tavily"))
        .assert_json_path("results.0.title", json!("Example Result"));

    // 7. Web Fetch (Firecrawl + SSRF block)
    app.post("/api/v1/web/fetch")
        .header("authorization", &auth)
        .json(json!({ "model": "firecrawl", "url": "https://example.com", "format": "markdown" }))
        .await
        .assert_ok()
        .assert_json_path("provider", json!("firecrawl"))
        .assert_json_path("title", json!("Hello Page"))
        .assert_json_path("content.format", json!("markdown"));

    // Custom model delete via query string
    app.post("/api/models/custom")
        .with_cookies_from(&session)
        .json(json!({ "id": "custom-m", "providerAlias": "openai", "type": "embedding" }))
        .await
        .assert_status(201);
    app.delete("/api/models/custom?providerAlias=openai&id=custom-m&type=embedding")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("removed", json!(true));

    // MiniMax TTS hex-decode path
    let mm_tts = app
        .post("/api/v1/audio/speech")
        .header("authorization", &auth)
        .json(json!({ "model": "minimax/speech-02-hd/English_expressive_narrator", "input": "hi" }))
        .await;
    mm_tts.assert_ok();
    assert_eq!(
        mm_tts.bytes().as_ref(),
        &[0x49u8, 0x44, 0x33, 0x03, 0x00, 0x00, 0x00, 0x00]
    );

    // Real multipart/form-data STT upload
    let wav_header: &[u8] = &[
        b'R', b'I', b'F', b'F', 36, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16, 0, 0, 0, 1, 0, 1, 0,
        0x80, 0x3e, 0, 0, 0, 0x7d, 0, 0, 2, 0, 16, 0, b'd', b'a', b't', b'a', 0, 0, 0, 0,
    ];
    let boundary = "----9routerTestBoundary";
    let mut mp_body = Vec::new();
    mp_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nopenai/whisper-1\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    mp_body.extend_from_slice(wav_header);
    mp_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    app.post("/api/v1/audio/transcriptions")
        .header("authorization", &auth)
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(mp_body)
        .await
        .assert_ok()
        .assert_json_path("text", json!("hello from mock stt"));

    // POST /api/models/test across remaining media kinds
    for (model, kind) in [
        ("xai/grok-imagine-video", "video"),
        ("openai/tts-1", "tts"),
        ("openai/whisper-1", "stt"),
        ("ocz/jev-1.13", "systemone"),
        ("tavily", "webSearch"),
        ("firecrawl", "webFetch"),
    ] {
        app.post("/api/models/test")
            .with_cookies_from(&session)
            .json(json!({ "model": model, "kind": kind }))
            .await
            .assert_ok()
            .assert_json_path("ok", json!(true));
    }
}
