use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use super::storage::{kv, now_iso};

fn base_dir() -> PathBuf {
    std::env::var("MITM_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| super::storage::data_dir().join("mitm"))
}

fn default_mitm_port() -> u64 {
    std::env::var("MITM_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0 && v <= 65535)
        .unwrap_or(20129)
}

pub fn ca_cert_path() -> PathBuf {
    base_dir().join("ca.crt")
}

pub fn ca_key_path() -> PathBuf {
    base_dir().join("ca.key")
}

fn certs_dir() -> PathBuf {
    base_dir().join("certs")
}

fn openssl(args: &[&str]) -> Result<String, String> {
    let output = Command::new("openssl")
        .args(args)
        .output()
        .map_err(|error| format!("Failed to run openssl: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("openssl failed: {stderr}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Ensure the root CA exists, generating it on first use.
pub fn ensure_ca() -> Result<Value, String> {
    let dir = base_dir();
    std::fs::create_dir_all(&dir).map_err(|error| format!("Failed to create {}: {error}", dir.display()))?;
    let cert = ca_cert_path();
    let key = ca_key_path();
    if cert.exists() && key.exists() {
        return ca_info();
    }
    openssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-keyout",
        key.to_str().unwrap_or(""),
        "-out",
        cert.to_str().unwrap_or(""),
        "-days",
        "3650",
        "-subj",
        "/CN=9router MITM Root CA/O=9router",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
    ])?;
    ca_info()
}

/// Parse the CA certificate metadata with openssl.
pub fn ca_info() -> Result<Value, String> {
    let cert = ca_cert_path();
    if !cert.exists() {
        return Ok(json!({
            "exists": false,
            "certPath": cert.display().to_string(),
            "keyPath": ca_key_path().display().to_string(),
        }));
    }
    let cert_arg = cert.to_str().unwrap_or("");
    let text = openssl(&[
        "x509",
        "-in",
        cert_arg,
        "-noout",
        "-subject",
        "-enddate",
        "-fingerprint",
        "-sha256",
    ])?;
    let mut subject = String::new();
    let mut expires_at = String::new();
    let mut fingerprint = String::new();
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("subject=") {
            subject = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("notAfter=") {
            expires_at = value.trim().to_string();
        } else if let Some(value) = line
            .strip_prefix("sha256 Fingerprint=")
            .or_else(|| line.strip_prefix("SHA256 Fingerprint="))
        {
            fingerprint = value.trim().to_string();
        }
    }
    Ok(json!({
        "exists": true,
        "subject": subject,
        "expiresAt": expires_at,
        "fingerprint": fingerprint,
        "certPath": cert.display().to_string(),
        "keyPath": ca_key_path().display().to_string(),
    }))
}

/// Read the CA certificate PEM for client installation.
pub fn ca_pem() -> Result<String, String> {
    ensure_ca()?;
    std::fs::read_to_string(ca_cert_path()).map_err(|error| format!("Failed to read CA certificate: {error}"))
}

/// Remove the root CA and every host certificate.
pub fn delete_ca() -> Result<(), String> {
    for path in [ca_cert_path(), ca_key_path()] {
        if path.exists() {
            std::fs::remove_file(&path).map_err(|error| format!("Failed to remove {}: {error}", path.display()))?;
        }
    }
    let certs = certs_dir();
    if certs.exists() {
        let _ = std::fs::remove_dir_all(&certs);
    }
    Ok(())
}

fn safe_host(host: &str) -> Result<String, String> {
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return Err("Invalid host".into());
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        return Err("Host must contain only letters, digits, dots, dashes or underscores".into());
    }
    Ok(host.to_string())
}

/// Generate (or reuse) a certificate for `host` signed by the root CA.
pub fn ensure_host_cert(host: &str) -> Result<Value, String> {
    let host = safe_host(host)?;
    ensure_ca()?;
    let dir = certs_dir();
    std::fs::create_dir_all(&dir).map_err(|error| format!("Failed to create {}: {error}", dir.display()))?;
    let cert = dir.join(format!("{host}.crt"));
    let key = dir.join(format!("{host}.key"));
    let ext = dir.join(format!("{host}.ext"));
    if !cert.exists() || !key.exists() {
        let ext_body = format!(
            "subjectAltName=DNS:{host}\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n"
        );
        std::fs::write(&ext, ext_body).map_err(|error| format!("Failed to write extension file: {error}"))?;
        openssl(&[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            key.to_str().unwrap_or(""),
            "-out",
            dir.join(format!("{host}.csr")).to_str().unwrap_or(""),
            "-subj",
            &format!("/CN={host}"),
        ])?;
        openssl(&[
            "x509",
            "-req",
            "-in",
            dir.join(format!("{host}.csr")).to_str().unwrap_or(""),
            "-CA",
            ca_cert_path().to_str().unwrap_or(""),
            "-CAkey",
            ca_key_path().to_str().unwrap_or(""),
            "-CAcreateserial",
            "-out",
            cert.to_str().unwrap_or(""),
            "-days",
            "30",
            "-extfile",
            ext.to_str().unwrap_or(""),
        ])?;
        let _ = std::fs::remove_file(dir.join(format!("{host}.csr")));
        let _ = std::fs::remove_file(&ext);
    }
    Ok(json!({
        "host": host,
        "certPath": cert.display().to_string(),
        "keyPath": key.display().to_string(),
    }))
}

/// MITM configuration and certificate status.
pub async fn status() -> laravel::Result<Value> {
    let default_port = default_mitm_port();
    let state = kv::get("mitmState", "state")
        .await?
        .unwrap_or_else(|| json!({ "enabled": false, "port": default_port, "updatedAt": Value::Null }));
    let ca = ca_info().unwrap_or_else(|error| json!({ "exists": false, "error": error }));
    let port = state.get("port").and_then(Value::as_u64).unwrap_or(default_port);
    Ok(json!({
        "enabled": state.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        "port": port,
        "updatedAt": state.get("updatedAt").cloned().unwrap_or(Value::Null),
        "ca": ca,
        "proxyUrl": format!("http://127.0.0.1:{port}"),
        "running": super::mitm_proxy::is_running(),
    }))
}

/// Persist MITM settings (enabled flag and listening port).
pub async fn update(input: &Value) -> laravel::Result<Value> {
    let default_port = default_mitm_port();
    let mut state = kv::get("mitmState", "state")
        .await?
        .unwrap_or_else(|| json!({ "enabled": false, "port": default_port }));
    if let Some(map) = state.as_object_mut() {
        if let Some(enabled) = input.get("enabled").and_then(Value::as_bool) {
            map.insert("enabled".into(), json!(enabled));
        }
        if let Some(port) = input.get("port").and_then(Value::as_u64) {
            map.insert("port".into(), json!(port));
        }
        if let Some(headers) = input.get("injectHeaders").and_then(Value::as_object) {
            map.insert("injectHeaders".into(), Value::Object(headers.clone()));
        }
        if let Some(accept) = input.get("acceptInvalidUpstreamCerts").and_then(Value::as_bool) {
            map.insert("acceptInvalidUpstreamCerts".into(), json!(accept));
        }
        map.insert("updatedAt".into(), json!(now_iso()));
    }
    kv::put("mitmState", "state", &state).await?;
    let enabled = state.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let port = state.get("port").and_then(Value::as_u64).unwrap_or(default_port) as u16;
    if enabled {
        super::mitm_proxy::start(port);
    } else {
        super::mitm_proxy::stop();
    }
    status().await
}

pub fn path_exists(path: &Path) -> bool {
    path.exists()
}
