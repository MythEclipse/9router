use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

use super::mitm;

static RUNNING: AtomicBool = AtomicBool::new(false);
static HANDLE: OnceLock<Mutex<Option<tokio::task::JoinHandle<()>>>> = OnceLock::new();

fn handle_slot() -> &'static Mutex<Option<tokio::task::JoinHandle<()>>> {
    HANDLE.get_or_init(|| Mutex::new(None))
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Start (or restart) the MITM proxy listener on `127.0.0.1:port`.
pub fn start(port: u16) {
    stop();
    let handle = laravel::task::spawn(async move {
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => {
                RUNNING.store(true, Ordering::SeqCst);
                loop {
                    match listener.accept().await {
                        Ok((socket, _)) => {
                            laravel::task::spawn(async move {
                                let _ = handle_client(socket).await;
                            });
                        }
                        Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                    }
                }
            }
            Err(error) => {
                eprintln!("MITM proxy failed to bind 127.0.0.1:{port}: {error}");
                RUNNING.store(false, Ordering::SeqCst);
            }
        }
    });
    if let Ok(mut slot) = handle_slot().lock() {
        *slot = Some(handle);
    }
}

/// Stop the MITM proxy listener if it is running.
pub fn stop() {
    if let Ok(mut slot) = handle_slot().lock()
        && let Some(handle) = slot.take()
    {
        handle.abort();
    }
    RUNNING.store(false, Ordering::SeqCst);
}

async fn read_headers<R: AsyncReadExt + Unpin>(stream: &mut R) -> std::io::Result<Vec<u8>> {
    let mut buffer = Vec::with_capacity(4096);
    let mut byte = [0u8; 1];
    while buffer.len() < 64 * 1024 {
        let read = stream.read(&mut byte).await?;
        if read == 0 {
            break;
        }
        buffer.push(byte[0]);
        if buffer.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    Ok(buffer)
}

async fn handle_client(mut socket: TcpStream) -> std::io::Result<()> {
    let head = read_headers(&mut socket).await?;
    if head.is_empty() {
        return Ok(());
    }
    let head_text = String::from_utf8_lossy(&head).to_string();
    let request_line = head_text.lines().next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("").to_string();

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(&target, 443);
        socket.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await?;
        let certificate = match mitm::ensure_host_cert(&host) {
            Ok(info) => info,
            Err(_) => return Ok(()),
        };
        let cert_path = certificate["certPath"].as_str().unwrap_or("");
        let key_path = certificate["keyPath"].as_str().unwrap_or("");
        let certs: Vec<CertificateDer<'static>> = match CertificateDer::from_pem_file(cert_path) {
            Ok(cert) => vec![cert],
            Err(_) => return Ok(()),
        };
        let key = match PrivateKeyDer::from_pem_file(key_path) {
            Ok(key) => key,
            Err(_) => return Ok(()),
        };
        let provider = std::sync::Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let config = match ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map(|builder| builder.with_no_client_auth())
            .and_then(|builder| builder.with_single_cert(certs, key))
        {
            Ok(config) => config,
            Err(_) => return Ok(()),
        };
        let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));
        let mut stream = match acceptor.accept(socket).await {
            Ok(tls) => tls,
            Err(_) => return Ok(()),
        };
        let request_head = read_headers(&mut stream).await?;
        if request_head.is_empty() {
            return Ok(());
        }
        let request = read_full_request(&mut stream, &request_head).await?;
        let scheme = "https";
        let response = forward(scheme, &host, port, &request).await;
        stream.write_all(&response).await?;
        stream.flush().await?;
        return Ok(());
    }

    if target.starts_with("http://") {
        let rest = target.trim_start_matches("http://");
        let (host_port, path) = match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, "/"),
        };
        let (host, port) = split_host_port(host_port, 80);
        let request = read_full_request(&mut socket, &head).await?;
        let request = rewrite_request_line(&request, path);
        let response = forward("http", &host, port, &request).await;
        socket.write_all(&response).await?;
        return Ok(());
    }

    Ok(())
}

fn rewrite_request_line(request: &[u8], path: &str) -> Vec<u8> {
    let text = String::from_utf8_lossy(request);
    if let Some((first, rest)) = text.split_once("\r\n") {
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("GET");
        let version = parts.nth(1).unwrap_or("HTTP/1.1");
        return format!("{method} {path} {version}\r\n{rest}").into_bytes();
    }
    request.to_vec()
}

fn split_host_port(value: &str, default_port: u16) -> (String, u16) {
    if let Some((host, port)) = value.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
    {
        return (host.to_string(), port);
    }
    (value.to_string(), default_port)
}

async fn read_full_request<R: AsyncReadExt + Unpin>(stream: &mut R, head: &[u8]) -> std::io::Result<Vec<u8>> {
    const MAX_BODY_BYTES: u64 = 16 * 1024 * 1024;
    let head_text = String::from_utf8_lossy(head);
    let content_length = head_text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<u64>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
        .min(MAX_BODY_BYTES);
    let mut body = Vec::new();
    if content_length > 0 {
        stream.take(content_length).read_to_end(&mut body).await?;
    }
    let mut request = head.to_vec();
    request.extend_from_slice(&body);
    Ok(request)
}

async fn forward(scheme: &str, host: &str, port: u16, request: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(request);
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((head, body)) => (head.to_string(), body.as_bytes().to_vec()),
        None => (text.to_string(), Vec::new()),
    };
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("GET / HTTP/1.1");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let authority = if port == default_port {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    let url = format!("{scheme}://{authority}{path}");
    let allow_test_loopback =
        std::env::var("APP_ENV").as_deref() == Ok("testing") && matches!(host, "127.0.0.1" | "localhost");
    if !allow_test_loopback
        && let Err(reason) = crate::services::gateway::proxy::validate_public_url(&url).await
    {
        let body = format!("{{\"error\":{{\"message\":\"Blocked target: {reason}\"}}}}");
        let mut result = format!(
            "HTTP/1.1 403 Forbidden\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        result.extend_from_slice(body.as_bytes());
        return result;
    }
    let accept_invalid = crate::services::storage::kv::get("mitmState", "state")
        .await
        .ok()
        .flatten()
        .and_then(|state| state.get("acceptInvalidUpstreamCerts").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(accept_invalid)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let mut builder = client.request(
        reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET),
        &url,
    );
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let lower = name.trim().to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "host" | "content-length" | "connection" | "proxy-connection"
            ) {
                continue;
            }
            builder = builder.header(name.trim(), value.trim());
        }
    }
    for (name, value) in injected_headers().await {
        builder = builder.header(name, value);
    }
    if !body.is_empty() {
        builder = builder.body(body);
    }
    match builder.send().await {
        Ok(response) => {
            let status = response.status();
            let headers = response.headers().clone();
            let bytes = response.bytes().await.unwrap_or_default();
            let mut output = format!(
                "HTTP/1.1 {} {}\r\n",
                status.as_u16(),
                status.canonical_reason().unwrap_or("")
            );
            for (name, value) in headers.iter() {
                let lower = name.as_str().to_ascii_lowercase();
                if matches!(lower.as_str(), "content-length" | "transfer-encoding" | "connection") {
                    continue;
                }
                if let Ok(value) = value.to_str() {
                    let safe_name = name.as_str().replace(['\r', '\n'], "");
                    let safe_val = value.replace(['\r', '\n'], "");
                    output.push_str(&format!("{safe_name}: {safe_val}\r\n"));
                }
            }
            output.push_str(&format!("content-length: {}\r\nconnection: close\r\n\r\n", bytes.len()));
            let mut result = output.into_bytes();
            result.extend_from_slice(&bytes);
            result
        }
        Err(error) => {
            let body = format!("{{\"error\":{{\"message\":\"MITM upstream error: {error}\"}}}}");
            let mut result = format!(
                "HTTP/1.1 502 Bad Gateway\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            result.extend_from_slice(body.as_bytes());
            result
        }
    }
}

async fn injected_headers() -> Vec<(String, String)> {
    let state = match crate::services::storage::kv::get("mitmState", "state").await {
        Ok(Some(state)) => state,
        _ => return Vec::new(),
    };
    let mut headers = Vec::new();
    if let Some(map) = state.get("injectHeaders").and_then(|v| v.as_object()) {
        for (name, value) in map {
            if let Some(value) = value.as_str() {
                headers.push((name.clone(), value.to_string()));
            }
        }
    }
    headers
}

/// Encode a byte slice as base64 (helper for future certificate exports).
pub fn encode_base64(input: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(input)
}
