use laravel::console::{Console, command};
use serde_json::json;

use crate::services::gateway::providers;
use crate::services::storage::{api_keys, combos};

/// Create a 9router API key and print it.
#[command("keys:create")]
pub async fn keys_create(name: String, console: &mut Console) -> laravel::Result<()> {
    let created = api_keys::create(&json!({ "name": name })).await?;
    let key = created.get("key").and_then(|value| value.as_str()).unwrap_or("");
    console.line(format!("Created API key {name}: {key}"));
    Ok(())
}

/// List configured 9router API keys.
#[command("keys:list")]
pub async fn keys_list(console: &mut Console) -> laravel::Result<()> {
    for key in api_keys::list().await? {
        let name = key.get("name").and_then(|v| v.as_str()).unwrap_or("(unnamed)");
        let value = key.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let active = key.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
        console.line(format!("{name}\t{value}\tactive={active}"));
    }
    Ok(())
}

/// List the built-in provider registry.
#[command("providers:list")]
pub async fn providers_list(console: &mut Console) {
    console.line(format!("{} providers registered", providers::all().len()));
    for entry in providers::all() {
        console.line(format!(
            "{}\t{}\t{} models",
            providers::id_of(entry),
            providers::alias_of(entry),
            providers::models(entry).len()
        ));
    }
}

/// List configured combos.
#[command("combos:list")]
pub async fn combos_list(console: &mut Console) -> laravel::Result<()> {
    for combo in combos::list().await? {
        let name = combo.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let models = combo.get("models").map(|v| v.to_string()).unwrap_or_default();
        console.line(format!("{name}\t{models}"));
    }
    Ok(())
}

const TOOL_ENV: &[(&str, &str)] = &[
    ("claude", "ANTHROPIC_BASE_URL"),
    ("gemini", "GEMINI_API_BASE"),
    ("codex", "OPENAI_BASE_URL"),
    ("cursor", "OPENAI_BASE_URL"),
    ("opencode", "OPENAI_BASE_URL"),
    ("qwen", "OPENAI_BASE_URL"),
    ("iflow", "OPENAI_BASE_URL"),
    ("grok", "OPENAI_BASE_URL"),
];

/// Print gateway connection settings for coding CLI tools.
#[command("connect")]
pub async fn connect(
    /// Restrict output to one tool id.
    tool: Option<String>,
    console: &mut Console,
) -> laravel::Result<()> {
    let settings = crate::services::storage::settings::read().await?;
    let stored = settings
        .get("cliTools")
        .and_then(|value| value.as_object())
        .cloned()
        .unwrap_or_default();
    let default_base = format!(
        "http://127.0.0.1:{}",
        std::env::var("SERVER_PORT").unwrap_or_else(|_| "20128".into())
    );
    for (id, env_var) in TOOL_ENV {
        if let Some(filter) = &tool
            && filter != id
        {
            continue;
        }
        let base = stored
            .get(*id)
            .and_then(|value| value.get("baseUrl"))
            .and_then(|value| value.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{default_base}/v1"));
        console.line(format!("{id}\t{env_var}={base}"));
    }
    Ok(())
}

/// Show configured API keys (or details for one key).
#[command("show")]
pub async fn show(
    /// API key value to inspect.
    key: Option<String>,
    console: &mut Console,
) -> laravel::Result<()> {
    if let Some(value) = key {
        match api_keys::find_by_key(&value).await? {
            Some(record) => {
                let name = record.get("name").and_then(|v| v.as_str()).unwrap_or("(unnamed)");
                let used = record.get("usedTokens").and_then(|v| v.as_i64()).unwrap_or(0);
                let limit = record.get("tokenLimit").and_then(|v| v.as_i64()).unwrap_or(0);
                console.line(format!("{name}\tusedTokens={used}\ttokenLimit={limit}"));
            }
            None => console.line("API key not found"),
        }
        return Ok(());
    }
    for key in api_keys::list().await? {
        let name = key.get("name").and_then(|v| v.as_str()).unwrap_or("(unnamed)");
        let value = key.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let active = key.get("isActive").and_then(|v| v.as_bool()).unwrap_or(true);
        console.line(format!("{name}\t{value}\tactive={active}"));
    }
    Ok(())
}

/// Show xAI video generation model configuration.
#[command("xai:video")]
pub async fn xai_video(console: &mut Console) -> laravel::Result<()> {
    let Some(entry) = providers::find("xai") else {
        console.line("xai provider is not registered");
        return Ok(());
    };
    let models = providers::models(entry);
    let video: Vec<String> = models
        .iter()
        .filter(|model| {
            let id = model.get("id").and_then(|v| v.as_str()).unwrap_or("");
            id.contains("video")
        })
        .filter_map(|model| model.get("id").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    if video.is_empty() {
        console.line("xai provider registered with no video models");
    } else {
        for id in video {
            console.line(format!("xai/{id}"));
        }
    }
    Ok(())
}

/// Show tray status or install the desktop autostart entry.
#[command("tray")]
pub async fn tray(
    /// Install an autostart entry for the current user.
    #[arg(long)]
    install: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let platform = std::env::consts::OS;
    let autostart = crate::services::tray::autostart_path();
    if install {
        match crate::services::tray::install() {
            Ok(path) => console.line(format!("Autostart entry written: {path}")),
            Err(error) => console.line(format!("Failed to write autostart entry: {error}")),
        }
    } else {
        let installed = !autostart.is_empty() && std::path::Path::new(&autostart).exists();
        console.line(format!(
            "platform={platform}\tautostart={autostart}\tinstalled={installed}"
        ));
    }
    Ok(())
}

/// Run the 9router HTTP server with launcher options.
#[command("serve")]
pub async fn serve(
    /// Port to listen on.
    #[arg(long, default_value_t = 20128)]
    port: u16,
    /// Host interface to bind.
    #[arg(long, default_value = "0.0.0.0")]
    host: String,
    /// Run in tray mode (records TRAY_ENABLED for the session).
    #[arg(long)]
    tray: bool,
    /// Skip the background startup update check.
    #[arg(long)]
    skip_update: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    if tray {
        unsafe { std::env::set_var("TRAY_ENABLED", "1") };
    }
    if !skip_update && !crate::services::update::checks_disabled() {
        tokio::spawn(async {
            if let Ok(client) = crate::services::update::build_client()
                && let Ok(Some(latest)) = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    crate::services::update::check(&client, env!("CARGO_PKG_VERSION")),
                )
                .await
            {
                let current = env!("CARGO_PKG_VERSION");
                tracing::info!("A newer 9router release is available: v{current} -> {latest} (run `9router update`)");
                eprintln!(
                    "[9router] A newer release is available: v{current} -> {latest}. Run `9router update` to upgrade."
                );
            }
        });
    }
    console.line(format!("Starting 9router on http://{host}:{port}"));
    let address = format!("{host}:{port}");
    match crate::app::create().serve(address).await {
        Ok(()) => Ok(()),
        Err(error) => Err(std::io::Error::other(error).into()),
    }
}

/// Generate or inspect the MITM root CA certificate.
#[command("mitm:cert")]
pub async fn mitm_cert(
    /// Generate a CA-signed certificate for this hostname.
    #[arg(long)]
    host: Option<String>,
    console: &mut Console,
) -> laravel::Result<()> {
    if let Some(host) = host {
        match crate::services::mitm::ensure_host_cert(&host) {
            Ok(info) => console.line(format!("host certificate: {}", info["certPath"].as_str().unwrap_or(""))),
            Err(error) => console.line(format!("failed: {error}")),
        }
        return Ok(());
    }
    match crate::services::mitm::ensure_ca() {
        Ok(info) => console.line(format!(
            "root CA: {} ({}), fingerprint {}",
            info["certPath"].as_str().unwrap_or(""),
            info["expiresAt"].as_str().unwrap_or("unknown expiry"),
            info["fingerprint"].as_str().unwrap_or("unknown")
        )),
        Err(error) => console.line(format!("failed: {error}")),
    }
    Ok(())
}

/// Show MITM proxy state and certificate status.
#[command("mitm:status")]
pub async fn mitm_status(console: &mut Console) -> laravel::Result<()> {
    let status = crate::services::mitm::status().await?;
    console.line(format!(
        "enabled={} port={} ca={}",
        status["enabled"],
        status["port"],
        if status["ca"]["exists"].as_bool().unwrap_or(false) {
            "present"
        } else {
            "missing"
        }
    ));
    Ok(())
}

/// Enable MITM proxy mode (optionally setting the listening port).
#[command("proxy:enable")]
pub async fn proxy_enable(
    /// Port for the MITM proxy listener.
    #[arg(long)]
    port: Option<u16>,
    console: &mut Console,
) -> laravel::Result<()> {
    let mut patch = json!({ "enabled": true });
    if let Some(port) = port {
        patch["port"] = json!(port);
    }
    let state = crate::services::mitm::update(&patch).await?;
    console.line(format!(
        "proxy enabled on port {}",
        state["port"].as_u64().unwrap_or(8080)
    ));
    Ok(())
}

/// Disable MITM proxy mode.
#[command("proxy:disable")]
pub async fn proxy_disable(console: &mut Console) -> laravel::Result<()> {
    crate::services::mitm::update(&json!({ "enabled": false })).await?;
    console.line("proxy disabled");
    Ok(())
}

/// Show current proxy mode status.
#[command("proxy:status")]
pub async fn proxy_status(console: &mut Console) -> laravel::Result<()> {
    let status = crate::services::mitm::status().await?;
    console.line(format!(
        "enabled={} running={} port={}",
        status["enabled"],
        status["running"].as_bool().unwrap_or(false),
        status["port"]
    ));
    Ok(())
}
