use std::sync::Arc;

use laravel::testing::prelude::*;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn openssl(args: &[&str]) {
    let status = std::process::Command::new("openssl").args(args).status().unwrap();
    assert!(status.success(), "openssl exited with {status}");
}

fn upstream_cert() -> (String, String) {
    let dir = std::env::temp_dir().join(format!("mitm-upstream-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cert = dir.join("up.crt");
    let key = dir.join("up.key");
    if !cert.exists() {
        openssl(&[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            key.to_str().unwrap(),
            "-out",
            cert.to_str().unwrap(),
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
        ]);
    }
    (cert.to_string_lossy().to_string(), key.to_string_lossy().to_string())
}

async fn start_http_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 8192];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let injected = request
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("x-mitm-test:"))
                    .map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default())
                    .unwrap_or_default();
                let body = format!("{{\"injected\":\"{injected}\"}}");
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (port, handle)
}

async fn start_https_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    let (cert_path, key_path) = upstream_cert();
    let cert = CertificateDer::from_pem_file(&cert_path).unwrap();
    let key = PrivateKeyDer::from_pem_file(&key_path).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(socket).await else {
                    return;
                };
                let mut buffer = vec![0u8; 8192];
                let read = tls.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let injected = request
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("x-mitm-test:"))
                    .map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default())
                    .unwrap_or_default();
                let body = format!("{{\"injected\":\"{injected}\"}}");
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tls.write_all(response.as_bytes()).await;
                let _ = tls.flush().await;
            });
        }
    });
    (port, handle)
}

#[laravel::test]
async fn mitm_proxy_forwards_http_and_intercepts_https(app: Application) {
    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();

    app.post("/api/mitm/cert/generate")
        .with_cookies_from(&session)
        .await
        .assert_status(201);
    let cert_response = app.get("/api/mitm/cert").with_cookies_from(&session).await;
    cert_response.assert_ok();
    let ca_pem = cert_response.text();

    let proxy_port = free_port();
    app.post("/api/mitm")
        .with_cookies_from(&session)
        .json(json!({
            "enabled": true,
            "port": proxy_port,
            "injectHeaders": { "x-mitm-test": "injected" },
            "acceptInvalidUpstreamCerts": true
        }))
        .await
        .assert_ok()
        .assert_json_path("enabled", json!(true));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let (http_port, http_handle) = start_http_upstream().await;
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET http://127.0.0.1:{http_port}/plain HTTP/1.1\r\nHost: 127.0.0.1:{http_port}\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    socket.read_to_end(&mut response).await.unwrap();
    let response_text = String::from_utf8_lossy(&response);
    assert!(response_text.contains("200 OK"), "plain response: {response_text}");
    assert!(
        response_text.contains("injected"),
        "injected header missing: {response_text}"
    );
    http_handle.abort();

    let (https_port, https_handle) = start_https_upstream().await;
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{proxy_port}")).unwrap())
        .add_root_certificate(reqwest::Certificate::from_pem(ca_pem.as_bytes()).unwrap())
        .build()
        .unwrap();
    let body: serde_json::Value = client
        .get(format!("https://localhost:{https_port}/secure"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["injected"], json!("injected"));
    https_handle.abort();

    app.post("/api/mitm")
        .with_cookies_from(&session)
        .json(json!({ "enabled": false }))
        .await
        .assert_ok()
        .assert_json_path("running", json!(false));
}
