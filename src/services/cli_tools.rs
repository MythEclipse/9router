use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use tokio::fs;

const JSON_TOOLS: &[&str] = &[
    "claude", "cline", "copilot", "crush", "droid", "kilo", "openclaw", "opencode", "pi", "smelt",
];
const SUPPORTED_TOOLS: &[&str] = &[
    "claude",
    "cline",
    "codex",
    "codewhale",
    "copilot",
    "crush",
    "deepseek-tui",
    "droid",
    "forge",
    "hermes",
    "kilo",
    "openclaw",
    "opencode",
    "pi",
    "smelt",
];

#[derive(Clone, Debug)]
pub struct CliTools {
    home: PathBuf,
}

impl CliTools {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn for_host() -> Result<Self, String> {
        if let Some(home) = Self::integration_test_home()? {
            return Ok(Self::new(home));
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| "Host home directory is unavailable".to_string())?;
        Ok(Self::new(home))
    }

    fn integration_test_home() -> Result<Option<PathBuf>, String> {
        let executable = match std::env::current_exe()
            .ok()
            .and_then(|path| std::fs::canonicalize(path).ok())
        {
            Some(executable) => executable,
            None => return Ok(None),
        };
        let under_test_output = executable.components().any(|part| part.as_os_str() == "deps")
            || (executable.components().any(|part| part.as_os_str() == "build")
                && executable.components().any(|part| part.as_os_str() == "out"));
        if !under_test_output {
            return Ok(None);
        }
        let Some(target) = executable
            .ancestors()
            .find(|path| path.file_name().is_some_and(|name| name == "target"))
        else {
            return Ok(None);
        };
        static TEST_HOME: OnceLock<Result<PathBuf, String>> = OnceLock::new();
        let home = TEST_HOME.get_or_init(|| {
            let binary = executable
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("integration")
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '-' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect::<String>();
            let home = target
                .join("cli-tools-integration-test-homes")
                .join(format!("{binary}-{}", std::process::id()));
            if home.exists() {
                std::fs::remove_dir_all(&home).map_err(|_| "Test CLI config root could not be reset".to_string())?;
            }
            std::fs::create_dir_all(&home).map_err(|_| "Test CLI config root could not be created".to_string())?;
            Ok(home)
        });
        home.clone().map(Some)
    }

    pub fn supports(tool: &str) -> bool {
        SUPPORTED_TOOLS.contains(&tool)
    }

    pub fn safe_path(&self, relative: &Path) -> Result<PathBuf, String> {
        if relative.as_os_str().is_empty() || relative.components().any(|part| !matches!(part, Component::Normal(_))) {
            return Err("Unsafe CLI config path".into());
        }
        let root = std::fs::canonicalize(&self.home).map_err(|_| "Host home directory is unavailable".to_string())?;
        let mut current = root.clone();
        let parts: Vec<_> = relative.components().collect();
        for (index, part) in parts.iter().enumerate() {
            current.push(part.as_os_str());
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err("CLI config path contains a symbolic link".into());
                }
                Ok(metadata) if index + 1 < parts.len() && !metadata.is_dir() => {
                    return Err("CLI config parent is not a directory".into());
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("CLI config path cannot be inspected".into()),
            }
        }
        if !current.starts_with(&root) {
            return Err("Unsafe CLI config path".into());
        }
        Ok(current)
    }

    pub async fn status(&self, tool: &str) -> Result<Value, String> {
        self.status_for(tool, None).await
    }

    pub async fn status_for(&self, tool: &str, profile: Option<&str>) -> Result<Value, String> {
        let path = self.config_path_for(tool, profile)?;
        let contents = match fs::read_to_string(&path).await {
            Ok(contents) => Some(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("CLI config file could not be read".into()),
        };
        let config = match (tool, contents.as_deref()) {
            ("hermes", Some(yaml)) => hermes_summary(yaml),
            ("codex" | "codewhale" | "forge", Some(toml)) => toml_summary(tool, toml),
            ("deepseek-tui", Some(toml)) => json!({ "toml": toml }),
            ("copilot", Some(raw)) => parse_jsonc(raw).unwrap_or(Value::Null),
            (_, Some(raw)) if JSON_TOOLS.contains(&tool) => {
                parse_jsonc(raw).ok_or_else(|| "CLI config file is not valid JSON".to_string())?
            }
            _ => Value::Null,
        };
        let has_api_key = if tool == "hermes" {
            self.hermes_env_path(profile)
                .ok()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .is_some_and(|env| env.lines().any(|line| line.starts_with("OPENAI_API_KEY=")))
        } else if tool == "codex" {
            contents.as_deref().is_some_and(|raw| raw.contains("Authorization"))
        } else {
            contains_secret(&config)
        };
        let public_config = redact_secrets(&config);
        let base_url = stored_base_url(tool, &config);
        let has_9router = base_url.as_deref().is_some_and(|url| {
            ["localhost", "127.0.0.1", "9router"]
                .iter()
                .any(|host| url.to_lowercase().contains(host))
        });
        let path_text = path.to_string_lossy().into_owned();
        let mut response = json!({
            "installed": path.exists(),
            "config": public_config.clone(),
            "settings": { "hasApiKey": has_api_key },
            "has9Router": has_9router,
            "authPath": path_text,
            "configPath": path_text,
            "hasBackup": has_backup(&path).await,
        });
        if tool == "claude" {
            let settings = public_config;
            response["settings"] = json!({
                "env": settings.get("env").cloned().unwrap_or_else(|| json!({})),
                "hasApiKey": has_api_key,
            });
        }
        if tool == "hermes" {
            let mut settings = hermes_settings(&config);
            settings["hasApiKey"] = json!(has_api_key);
            response["settings"] = settings;
            response["has9Router"] = json!(hermes_has_9router(&config));
        }
        Ok(response)
    }

    pub async fn apply(&self, tool: &str, input: &Value) -> Result<Value, String> {
        let profile = input.get("profile").and_then(Value::as_str);
        self.apply_for(tool, input, profile).await
    }

    pub async fn apply_for(&self, tool: &str, input: &Value, profile: Option<&str>) -> Result<Value, String> {
        let path = self.config_path_for(tool, profile)?;
        match tool {
            "hermes" => return self.apply_hermes(input, &path, profile).await,
            "deepseek-tui" => return self.apply_deepseek(input, &path).await,
            "codex" | "codewhale" | "forge" => return self.apply_toml(tool, input, &path).await,
            _ => {}
        }
        let existing = read_json_for_update(&path).await?;
        let mut config = existing.unwrap_or_else(|| if tool == "copilot" { json!([]) } else { json!({}) });
        if !config.is_object() && !(tool == "copilot" && config.is_array()) {
            return Err("Existing CLI config is not a JSON object".into());
        }

        match tool {
            "claude" => apply_claude(&mut config, input)?,
            "cline" => apply_cline(&mut config, input)?,
            "copilot" => apply_copilot(&mut config, input)?,
            "crush" => apply_crush(&mut config, input)?,
            "droid" => apply_droid(&mut config, input)?,
            "kilo" => apply_kilo(&mut config, input)?,
            "openclaw" => apply_openclaw(&mut config, input)?,
            "opencode" => apply_opencode(&mut config, input)?,
            "pi" => apply_pi(&mut config, input)?,
            "smelt" => apply_smelt(&mut config, input)?,
            _ => return Err("This CLI tool is not supported by the filesystem configurator".into()),
        }

        write_json(&path, &config).await?;
        match tool {
            "cline" => {
                let _ = self.write_cline_secret(input).await;
            }
            "kilo" => {
                let _ = self.write_kilo_vscode(input, false).await;
            }
            "openclaw" => {
                let _ = self.write_openclaw_agent_models(input).await;
            }
            "claude" => {
                let enabled = input.get("exaMcpEnabled").and_then(Value::as_bool) == Some(true);
                let _ = self.write_claude_mcp(enabled).await;
            }
            _ => {}
        }
        Ok(json!({
            "success": true,
            "message": format!("{} settings applied successfully!", display_name(tool)),
            "authPath": path.to_string_lossy(),
        }))
    }

    pub async fn reset(&self, tool: &str) -> Result<Value, String> {
        self.reset_for(tool, None).await
    }

    pub async fn reset_for(&self, tool: &str, profile: Option<&str>) -> Result<Value, String> {
        let path = self.config_path_for(tool, profile)?;
        if tool == "hermes" {
            return self.reset_hermes(&path).await;
        }
        if tool == "deepseek-tui" {
            if let Err(error) = fs::symlink_metadata(&path).await {
                if error.kind() == std::io::ErrorKind::NotFound {
                    return Ok(json!({ "success": true, "message": "No settings file to reset" }));
                }
                return Err("CLI config file could not be inspected".into());
            }
            if path.exists() {
                write_text(&path, "provider = \"deepseek\"\n").await?;
            }
            return Ok(json!({ "success": true, "message": "9router config reset to DeepSeek defaults" }));
        }
        if tool == "codex" || tool == "codewhale" || tool == "forge" {
            match fs::read_to_string(&path).await {
                Ok(raw) => {
                    let updated = remove_toml_install(tool, &raw);
                    if updated != raw {
                        write_text(&path, &updated).await?;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("CLI config file could not be read".into()),
            }
            if tool == "codex" {
                let _ = self.reset_codex_auth().await;
            }
            return Ok(json!({ "success": true, "message": "9Router settings removed" }));
        }
        let Some(mut config) = read_json_for_update(&path).await? else {
            return Ok(json!({ "success": true, "message": "No settings file to reset" }));
        };
        match tool {
            "claude" => reset_claude(&mut config),
            "cline" => reset_cline(&mut config),
            "copilot" => reset_copilot(&mut config),
            "crush" => remove_nested(&mut config, &["providers", "9router"]),
            "droid" => reset_droid(&mut config),
            "kilo" => {
                remove_nested(&mut config, &["openai-compatible"]);
                remove_nested(&mut config, &["9router"]);
            }
            "openclaw" => reset_openclaw(&mut config),
            "opencode" => reset_opencode(&mut config),
            "pi" => remove_nested(&mut config, &["providers", "9router"]),
            "smelt" => {
                if let Some(object) = config.as_object_mut() {
                    for key in ["baseUrl", "apiKey", "model", "_managedBy"] {
                        object.remove(key);
                    }
                }
            }
            _ => return Err("This CLI tool is not supported by the filesystem configurator".into()),
        }
        write_json(&path, &config).await?;
        if tool == "cline" {
            let secret_path = self.safe_path(Path::new(".cline/data/secrets.json"))?;
            if let Some(mut secrets) = read_json_for_update(&secret_path).await? {
                if let Some(object) = secrets.as_object_mut() {
                    object.remove("openAiApiKey");
                }
                let _ = write_json(&secret_path, &secrets).await;
            }
        }
        if tool == "kilo" {
            let _ = self.write_kilo_vscode(&json!({}), true).await;
        }
        if tool == "claude" {
            let _ = self.write_claude_mcp(false).await;
        }
        Ok(json!({ "success": true, "message": "9Router settings removed" }))
    }

    pub async fn all_statuses(&self) -> Value {
        let mut statuses = Map::new();
        for tool in SUPPORTED_TOOLS {
            let status = self
                .status(tool)
                .await
                .unwrap_or_else(|_| json!({ "installed": false }));
            statuses.insert((*tool).to_string(), status);
        }
        Value::Object(statuses)
    }

    pub async fn hermes_profiles(&self) -> Result<Value, String> {
        let names = self.hermes_profile_names().await?;
        let mut profiles = Vec::new();
        for name in std::iter::once("default".to_string()).chain(names) {
            let profile = if name == "default" { None } else { Some(name.as_str()) };
            let status = self.status_for("hermes", profile).await?;
            let model = status.pointer("/settings/model").cloned().unwrap_or(Value::Null);
            let config_path = status.get("configPath").and_then(Value::as_str).unwrap_or("");
            let directory = Path::new(config_path).parent().unwrap_or(Path::new(""));
            let relative_directory = directory
                .strip_prefix(
                    std::fs::canonicalize(&self.home).map_err(|_| "Host home directory is unavailable".to_string())?,
                )
                .unwrap_or(directory);
            let profile_yaml = self.safe_path(&relative_directory.join("profile.yaml"))?;
            let display_name = fs::read_to_string(profile_yaml)
                .await
                .ok()
                .and_then(|yaml| yaml_value(&yaml, "display_name").as_str().map(str::to_string));
            profiles.push(json!({
                "name": name,
                "dir": directory.to_string_lossy(),
                "isDefault": profile.is_none(),
                "displayName": display_name,
                "command": if profile.is_none() { "hermes".to_string() } else { format!("hermes -p {name}") },
                "alias": profile.map(|_| name.clone()),
                "model": model.get("default").cloned().unwrap_or(Value::Null),
                "baseUrl": model.get("base_url").cloned().unwrap_or(Value::Null),
                "has9Router": status.get("has9Router").and_then(Value::as_bool).unwrap_or(false)
            }));
        }
        Ok(json!({ "profiles": profiles }))
    }

    async fn hermes_profile_names(&self) -> Result<Vec<String>, String> {
        let root = self.safe_path(Path::new(".hermes/profiles"))?;
        let mut entries = match fs::read_dir(root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err("Hermes profiles could not be read".into()),
        };
        let mut profiles = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| "Hermes profiles could not be read".to_string())?
        {
            if !entry
                .file_type()
                .await
                .map_err(|_| "Hermes profiles could not be read".to_string())?
                .is_dir()
            {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if valid_hermes_profile_name(&name) && self.hermes_config_path(Some(&name)).is_ok() {
                profiles.push(name);
            }
        }
        profiles.sort();
        Ok(profiles)
    }

    fn config_path_for(&self, tool: &str, profile: Option<&str>) -> Result<PathBuf, String> {
        let relative = match tool {
            "claude" => ".claude/settings.json",
            "cline" => ".cline/data/globalState.json",
            "codex" => ".codex/config.toml",
            "codewhale" => ".codewhale/config.toml",
            "copilot" => ".config/Code/User/chatLanguageModels.json",
            "crush" => ".config/crush/crush.json",
            "deepseek-tui" => ".deepseek/config.toml",
            "droid" => ".factory/settings.json",
            "forge" => ".forge/config.toml",
            "hermes" => return self.hermes_config_path(profile),
            "kilo" => ".local/share/kilo/auth.json",
            "openclaw" => ".openclaw/openclaw.json",
            "opencode" => ".config/opencode/opencode.json",
            "pi" => {
                let agent = self.safe_path(Path::new(".pi/agent"))?;
                let root = self.safe_path(Path::new(".pi"))?;
                return if agent.is_dir() || !root.exists() {
                    self.safe_path(Path::new(".pi/agent/models.json"))
                } else {
                    self.safe_path(Path::new(".pi/models.json"))
                };
            }
            "smelt" => ".smelt/config.json",
            _ => return Err(format!("Unsupported CLI tool: {tool}")),
        };
        self.safe_path(Path::new(relative))
    }

    fn hermes_config_path(&self, profile: Option<&str>) -> Result<PathBuf, String> {
        let name = profile
            .map(str::trim)
            .filter(|name| !name.is_empty() && *name != "default");
        let relative = match name {
            None => PathBuf::from(".hermes/config.yaml"),
            Some(name) if valid_hermes_profile_name(name) => {
                let directory = PathBuf::from(".hermes/profiles").join(name);
                let profile_dir = self.safe_path(&directory)?;
                let has_identity = [
                    "config.yaml",
                    ".env",
                    "SOUL.md",
                    "profile.yaml",
                    "auth.json",
                    "state.db",
                ]
                .iter()
                .any(|file| self.safe_path(&directory.join(file)).is_ok_and(|path| path.exists()));
                if !profile_dir.is_dir() || !has_identity {
                    return Err("Hermes profile not found".into());
                }
                directory.join("config.yaml")
            }
            Some(_) => return Err("Invalid Hermes profile name".into()),
        };
        self.safe_path(&relative)
    }

    fn hermes_env_path(&self, profile: Option<&str>) -> Result<PathBuf, String> {
        let config = self.hermes_config_path(profile)?;
        let directory = config
            .parent()
            .ok_or_else(|| "Unsafe Hermes profile path".to_string())?;
        let relative = directory
            .strip_prefix(
                std::fs::canonicalize(&self.home).map_err(|_| "Host home directory is unavailable".to_string())?,
            )
            .map_err(|_| "Unsafe Hermes profile path".to_string())?;
        self.safe_path(&relative.join(".env"))
    }

    async fn write_kilo_vscode(&self, input: &Value, remove: bool) -> Result<(), String> {
        let path = self.safe_path(Path::new(".config/Code/User/settings.json"))?;
        let mut settings = read_json_for_update(&path).await?.unwrap_or_else(|| json!({}));
        let object = settings
            .as_object_mut()
            .ok_or_else(|| "Existing editor settings are not a JSON object".to_string())?;
        if remove {
            object.remove("kilocode.customProvider");
            object.remove("kilocode.defaultModel");
        } else {
            object.insert(
                "kilocode.customProvider".into(),
                json!({
                    "name": "9Router",
                    "baseURL": string_field(input, "baseUrl")?,
                    "apiKey": string_field(input, "apiKey")?,
                }),
            );
            object.insert("kilocode.defaultModel".into(), json!(string_field(input, "model")?));
        }
        write_json(&path, &settings).await
    }

    async fn write_claude_mcp(&self, enabled: bool) -> Result<(), String> {
        let path = self.safe_path(Path::new(".claude.json"))?;
        let mut config = read_json_for_update(&path).await?.unwrap_or_else(|| json!({}));
        let root = config
            .as_object_mut()
            .ok_or_else(|| "Existing Claude config is not a JSON object".to_string())?;
        let servers = root.entry("mcpServers").or_insert_with(|| json!({}));
        let servers = servers
            .as_object_mut()
            .ok_or_else(|| "Existing Claude MCP server map is invalid".to_string())?;
        if enabled {
            servers.insert("exa".into(), json!({ "type": "http", "url": "https://mcp.exa.ai/mcp" }));
        } else {
            servers.remove("exa");
            if servers.is_empty() {
                root.remove("mcpServers");
            }
        }
        write_json(&path, &config).await
    }

    async fn write_cline_secret(&self, input: &Value) -> Result<(), String> {
        let secret_path = self.safe_path(Path::new(".cline/data/secrets.json"))?;
        let mut secrets = read_json_for_update(&secret_path).await?.unwrap_or_else(|| json!({}));
        secrets["openAiApiKey"] = json!(string_field(input, "apiKey")?);
        write_json(&secret_path, &secrets).await
    }

    async fn reset_codex_auth(&self) -> Result<(), String> {
        let path = self.safe_path(Path::new(".codex/auth.json"))?;
        let Some(mut auth) = read_json_for_update(&path).await? else {
            return Ok(());
        };
        let Some(object) = auth.as_object_mut() else {
            return Ok(());
        };
        object.remove("OPENAI_API_KEY");
        object.remove("auth_mode");
        if object.is_empty() {
            backup_existing(&path).await?;
            fs::remove_file(path)
                .await
                .map_err(|_| "Codex auth config could not be removed".to_string())?;
        } else {
            write_json(&path, &auth).await?;
        }
        Ok(())
    }

    async fn write_openclaw_agent_models(&self, input: &Value) -> Result<(), String> {
        let config_path = self.config_path_for("openclaw", None)?;
        let Some(config) = read_json_for_update(&config_path).await? else {
            return Ok(());
        };
        let Some(agents) = config.pointer("/agents/list").and_then(Value::as_array) else {
            return Ok(());
        };
        let home = std::fs::canonicalize(&self.home).map_err(|_| "Host home directory is unavailable".to_string())?;
        let model = input.get("model").and_then(Value::as_str).unwrap_or("");
        let base_url = normalise_base_url(string_field(input, "baseUrl")?, true);
        let api_key = string_field(input, "apiKey")?;
        for agent in agents {
            let Some(directory) = agent.get("agentDir").and_then(Value::as_str) else {
                continue;
            };
            let Ok(relative) = Path::new(directory).strip_prefix(&home) else {
                continue;
            };
            let Ok(models_path) = self.safe_path(&relative.join("models.json")) else {
                continue;
            };
            let mut models_config = match read_json_for_update(&models_path).await {
                Ok(Some(config)) => config,
                Ok(None) => json!({}),
                Err(_) => continue,
            };
            let Some(root) = models_config.as_object_mut() else {
                continue;
            };
            let Some(providers) = root.entry("providers").or_insert_with(|| json!({})).as_object_mut() else {
                continue;
            };
            let model_id = agent
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| input.pointer(&format!("/agentModels/{id}")))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .unwrap_or(model);
            providers.insert(
                "9router".into(),
                json!({
                    "baseUrl": base_url,
                    "apiKey": api_key,
                    "api": "openai-completions",
                    "models": [{ "id": model_id, "name": model_id }]
                }),
            );
            write_json(&models_path, &models_config).await?;
        }
        Ok(())
    }

    async fn apply_toml(&self, tool: &str, input: &Value, path: &Path) -> Result<Value, String> {
        let raw = read_text_optional(path).await?;
        let (updated, key) = match tool {
            "codex" => patch_codex_toml(raw.as_deref().unwrap_or(""), input)?,
            "codewhale" | "forge" => {
                let base = normalise_base_url(string_field(input, "baseUrl")?, true);
                let model = input
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("provider/model-id");
                let key = string_field(input, "apiKey")?;
                let updated = patch_toml_section(
                    raw.as_deref().unwrap_or(""),
                    "openai",
                    &[
                        ("api_key", toml_string(key)),
                        ("base_url", toml_string(&base)),
                        ("model", toml_string(model)),
                    ],
                );
                (updated, key.to_string())
            }
            _ => return Err("Unsupported TOML CLI tool".into()),
        };
        write_text(path, &updated).await?;
        Ok(json!({
            "success": true,
            "message": format!("{} settings applied successfully!", display_name(tool)),
            "authPath": path.to_string_lossy(),
            "hasApiKey": !key.is_empty(),
        }))
    }

    async fn apply_deepseek(&self, input: &Value, path: &Path) -> Result<Value, String> {
        let base = normalise_base_url(string_field(input, "baseUrl")?, true);
        let key = string_field(input, "apiKey")?;
        let model = string_field(input, "model")?;
        let text = format!(
            "provider = \"openai\"\n\n[providers.openai]\nbase_url = {}\napi_key = {}\nmodel = {}\n",
            toml_string(&base),
            toml_string(key),
            toml_string(model),
        );
        write_text(path, &text).await?;
        Ok(json!({
            "success": true,
            "message": "DeepSeek TUI settings applied successfully!",
            "authPath": path.to_string_lossy(),
        }))
    }

    async fn apply_hermes(&self, input: &Value, path: &Path, profile: Option<&str>) -> Result<Value, String> {
        if input.get("applyToAll").and_then(Value::as_bool) == Some(true) {
            return Err("Hermes bulk apply is not supported by this handler".into());
        }
        if input.get("audio").is_some() {
            return Err("Hermes audio transcription settings are not supported by this handler".into());
        }
        let base = normalise_base_url(string_field(input, "baseUrl")?, true);
        let key = input.get("apiKey").and_then(Value::as_str).unwrap_or("");
        if key.contains(['\n', '\r']) {
            return Err("apiKey contains an invalid line break".into());
        }
        let raw = read_text_optional(path).await?.unwrap_or_default();
        let updated = if let Some(selections) = input.get("selections").and_then(Value::as_array) {
            let mut updated = raw;
            for selection in selections {
                let role = selection.get("role").and_then(Value::as_str).unwrap_or("");
                let model = selection
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "model is required".to_string())?;
                updated = match role {
                    "default" => upsert_hermes_model(&updated, model, &base),
                    "delegation" => upsert_hermes_named_block(&updated, "delegation", None, model, &base),
                    role if valid_hermes_role(role) => {
                        upsert_hermes_named_block(&updated, "auxiliary", Some(role), model, &base)
                    }
                    _ => return Err("Invalid Hermes model role".into()),
                };
            }
            if selections.is_empty() {
                return Err("model is required".into());
            }
            updated
        } else {
            let model = string_field(input, "model")?;
            upsert_hermes_model(&raw, model, &base)
        };
        write_text(path, &updated).await?;
        if !key.is_empty() {
            let env_path = self.hermes_env_path(profile)?;
            let env = read_text_optional(&env_path).await?.unwrap_or_default();
            write_text(&env_path, &upsert_env(&env, "OPENAI_API_KEY", key)).await?;
        }
        Ok(json!({
            "success": true,
            "message": "Hermes settings applied successfully!",
            "configPath": path.to_string_lossy(),
        }))
    }

    async fn reset_hermes(&self, path: &Path) -> Result<Value, String> {
        let raw = match fs::read_to_string(path).await {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({ "success": true, "message": "No settings file to reset" }));
            }
            Err(_) => return Err("Hermes config file could not be read".into()),
        };
        let updated = remove_hermes_custom_blocks(&raw);
        if updated != raw {
            write_text(path, &updated).await?;
        }
        Ok(json!({ "success": true, "message": "Hermes settings reset successfully" }))
    }
}

fn apply_claude(config: &mut Value, input: &Value) -> Result<(), String> {
    let env_input = input
        .get("env")
        .and_then(Value::as_object)
        .ok_or_else(|| "env settings are required".to_string())?;
    let config = config.as_object_mut().expect("validated JSON object");
    let env = config.entry("env").or_insert_with(|| json!({}));
    let env = env
        .as_object_mut()
        .ok_or_else(|| "Existing Claude env settings are invalid".to_string())?;
    for (key, value) in env_input {
        if let Some(value) = value.as_str() {
            env.insert(key.clone(), json!(value));
        }
    }
    Ok(())
}

fn apply_cline(config: &mut Value, input: &Value) -> Result<(), String> {
    let url = normalise_base_url(string_field(input, "baseUrl")?, false);
    let model = string_field(input, "model")?;
    string_field(input, "apiKey")?;
    let object = config.as_object_mut().expect("validated JSON object");
    object.insert("actModeApiProvider".into(), json!("openai"));
    object.insert("planModeApiProvider".into(), json!("openai"));
    object.insert("openAiBaseUrl".into(), json!(url));
    object.insert("openAiModelId".into(), json!(model));
    object.insert("planModeOpenAiModelId".into(), json!(model));
    Ok(())
}

fn apply_copilot(config: &mut Value, input: &Value) -> Result<(), String> {
    let entries = if config.is_array() {
        config.as_array_mut().expect("checked array")
    } else if let Some(entries) = config.get_mut("entries").and_then(Value::as_array_mut) {
        entries
    } else {
        return Err("Existing Copilot settings are not an array".into());
    };
    entries.retain(|entry| entry.get("name").and_then(Value::as_str) != Some("9Router"));
    let base = normalise_base_url(string_field(input, "baseUrl")?, true);
    let api_key = string_field(input, "apiKey")?;
    let models = requested_models(input);
    let models = if models.is_empty() {
        vec![string_field(input, "model")?.to_string()]
    } else {
        models
    };
    entries.push(json!({
        "name": "9Router",
        "vendor": "azure",
        "apiKey": api_key,
        "models": models.into_iter().map(|id| json!({
            "id": id,
            "name": id,
            "url": format!("{base}/chat/completions#models.ai.azure.com"),
            "toolCalling": true,
            "vision": false,
            "maxInputTokens": 128000,
            "maxOutputTokens": 16384
        })).collect::<Vec<_>>()
    }));
    Ok(())
}

fn apply_crush(config: &mut Value, input: &Value) -> Result<(), String> {
    let url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let key = string_field(input, "apiKey")?;
    let model = input
        .get("model")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("provider/model-id");
    let root = config.as_object_mut().expect("validated JSON object");
    let providers = root
        .entry("providers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing Crush providers are invalid".to_string())?;
    providers.insert(
        "9router".into(),
        json!({
            "type": "openai-compat", "base_url": url, "api_key": key,
            "models": [{ "id": model, "name": model, "context_window": 128000 }]
        }),
    );
    Ok(())
}

fn apply_droid(config: &mut Value, input: &Value) -> Result<(), String> {
    let url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let key = string_field(input, "apiKey")?;
    let models = model_ids(input)?;
    let root = config.as_object_mut().expect("validated JSON object");
    let entries = root
        .entry("customModels")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| "Existing Droid models are invalid".to_string())?;
    entries.retain(|entry| {
        !entry
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("custom:9Router"))
    });
    for (index, model) in models.iter().enumerate() {
        entries.push(json!({
            "model": model, "id": format!("custom:9Router-{index}"), "index": index,
            "baseUrl": url, "apiKey": key, "displayName": model,
            "maxOutputTokens": 131072, "noImageSupport": false, "provider": "openai"
        }));
    }
    Ok(())
}

fn apply_kilo(config: &mut Value, input: &Value) -> Result<(), String> {
    let key = string_field(input, "apiKey")?;
    let url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let model = string_field(input, "model")?;
    let auth = config.as_object_mut().expect("validated JSON object");
    auth.insert(
        "openai-compatible".into(),
        json!({
            "type": "api-key", "apiKey": key, "baseUrl": url, "model": model
        }),
    );
    Ok(())
}

fn apply_openclaw(config: &mut Value, input: &Value) -> Result<(), String> {
    let url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let api_key = string_field(input, "apiKey")?;
    let model = string_field(input, "model")?;
    let root = config.as_object_mut().expect("validated JSON object");
    let models = root
        .entry("models")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenClaw models are invalid".to_string())?;
    let providers = models
        .entry("providers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenClaw providers are invalid".to_string())?;
    let agent_models = input.get("agentModels").and_then(Value::as_object);
    let mut model_ids = vec![model.to_string()];
    if let Some(overrides) = agent_models {
        for value in overrides.values().filter_map(Value::as_str) {
            if !model_ids.iter().any(|existing| existing == value) {
                model_ids.push(value.to_string());
            }
        }
    }
    providers.insert(
        "9router".into(),
        json!({
            "baseUrl": url, "apiKey": api_key, "api": "openai-completions",
            "models": model_ids.iter().map(|id| json!({"id": id, "name": id})).collect::<Vec<_>>()
        }),
    );
    let agents = root
        .entry("agents")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenClaw agents are invalid".to_string())?;
    let defaults = agents
        .entry("defaults")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenClaw defaults are invalid".to_string())?;
    let allowlist = defaults
        .entry("models")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenClaw model allowlist is invalid".to_string())?;
    allowlist.retain(|id, _| !id.starts_with("9router/"));
    for id in &model_ids {
        allowlist.insert(format!("9router/{id}"), json!({}));
    }
    defaults
        .entry("model")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenClaw default model is invalid".to_string())?
        .insert("primary".into(), json!(format!("9router/{model}")));
    if let Some(list) = agents.get_mut("list").and_then(Value::as_array_mut) {
        for agent in list {
            let id = agent.get("id").and_then(Value::as_str);
            if let Some(model) = id
                .and_then(|id| agent_models.and_then(|map| map.get(id)))
                .and_then(Value::as_str)
            {
                agent
                    .as_object_mut()
                    .ok_or_else(|| "Existing OpenClaw agent is invalid".to_string())?
                    .insert("model".into(), json!(format!("9router/{model}")));
            }
        }
    }
    Ok(())
}

fn apply_opencode(config: &mut Value, input: &Value) -> Result<(), String> {
    let url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let api_key = string_field(input, "apiKey")?;
    let ids = model_ids(input)?;
    let root = config.as_object_mut().expect("validated JSON object");
    let providers = root
        .entry("provider")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenCode providers are invalid".to_string())?;
    let provider = providers
        .entry("9router")
        .or_insert_with(|| {
            json!({
                "npm": "@ai-sdk/openai-compatible", "options": {}, "models": {}
            })
        })
        .as_object_mut()
        .ok_or_else(|| "Existing OpenCode provider is invalid".to_string())?;
    let options = provider
        .entry("options")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenCode provider options are invalid".to_string())?;
    options.insert("baseURL".into(), json!(url));
    options.insert("apiKey".into(), json!(api_key));
    let models = provider
        .entry("models")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing OpenCode model map is invalid".to_string())?;
    for id in &ids {
        let model = models.entry(id).or_insert_with(|| {
            json!({
                "name": id, "modalities": { "input": ["text", "image"], "output": ["text"] }
            })
        });
        if model.get("name").is_none() {
            model
                .as_object_mut()
                .expect("JSON model object")
                .insert("name".into(), json!(id));
        }
    }
    let active_model = input
        .get("activeModel")
        .and_then(Value::as_str)
        .or_else(|| ids.first().map(String::as_str))
        .unwrap_or("");
    root.insert(
        "model".into(),
        json!(if active_model.is_empty() {
            String::new()
        } else {
            format!("9router/{active_model}")
        }),
    );
    if let Some(subagent) = input
        .get("subagentModel")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        let agents = root
            .entry("agent")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| "Existing OpenCode agents are invalid".to_string())?;
        let explorer = agents
            .entry("explorer")
            .or_insert_with(|| {
                json!({
                    "description": "Fast explorer subagent for codebase exploration", "mode": "subagent"
                })
            })
            .as_object_mut()
            .ok_or_else(|| "Existing OpenCode explorer is invalid".to_string())?;
        explorer.insert("model".into(), json!(format!("9router/{subagent}")));
    }
    Ok(())
}

fn apply_pi(config: &mut Value, input: &Value) -> Result<(), String> {
    let url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let api_key = input.get("apiKey").and_then(Value::as_str).unwrap_or("");
    let requested = input
        .get("models")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|model| match model {
                    Value::String(id) => Some(json!({ "id": id })),
                    Value::Object(model) if model.get("id").and_then(Value::as_str).is_some() => {
                        Some(Value::Object(model.clone()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let requested = if requested.is_empty() {
        vec![json!({ "id": string_field(input, "model")? })]
    } else {
        requested
    };
    let root = config.as_object_mut().expect("validated JSON object");
    let providers = root
        .entry("providers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing Pi providers are invalid".to_string())?;
    let provider = providers
        .entry("9router")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "Existing Pi provider is invalid".to_string())?;
    provider.insert("baseUrl".into(), json!(url));
    if !api_key.is_empty() {
        provider.insert("apiKey".into(), json!(api_key));
    }
    provider.entry("api").or_insert_with(|| json!("openai-completions"));
    let existing = provider
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut merged = Vec::new();
    for request in requested {
        let model = request
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .unwrap_or("provider/model-id");
        let prior = existing
            .iter()
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some(model))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut item = prior.as_object().cloned().unwrap_or_default();
        if let Some(request) = request.as_object() {
            item.extend(request.clone());
        }
        item.insert("id".into(), json!(model));
        item.entry("name").or_insert_with(|| json!(model));
        merged.push(Value::Object(item));
    }
    provider.insert("models".into(), Value::Array(merged));
    Ok(())
}

fn apply_smelt(config: &mut Value, input: &Value) -> Result<(), String> {
    let object = config.as_object_mut().expect("validated JSON object");
    object.insert(
        "baseUrl".into(),
        json!(normalise_base_url(string_field(input, "baseUrl")?, true)),
    );
    object.insert("apiKey".into(), json!(string_field(input, "apiKey")?));
    let old_model = object
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("provider/model-id");
    object.insert(
        "model".into(),
        json!(
            input
                .get("model")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or(old_model)
        ),
    );
    object.insert("_managedBy".into(), json!("9router"));
    Ok(())
}

fn reset_claude(config: &mut Value) {
    if let Some(env) = config.get_mut("env").and_then(Value::as_object_mut) {
        for key in [
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_SMALL_FAST_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
        ] {
            env.remove(key);
        }
        if env.is_empty() {
            config.as_object_mut().expect("object").remove("env");
        }
    }
}

fn reset_cline(config: &mut Value) {
    let Some(object) = config.as_object_mut() else { return };
    if object.get("actModeApiProvider").and_then(Value::as_str) == Some("openai") {
        for key in ["openAiBaseUrl", "openAiModelId", "planModeOpenAiModelId"] {
            object.remove(key);
        }
        object.insert("actModeApiProvider".into(), json!("cline"));
        object.insert("planModeApiProvider".into(), json!("cline"));
    }
}

fn reset_copilot(config: &mut Value) {
    if let Some(entries) = config.as_array_mut() {
        entries.retain(|entry| entry.get("name").and_then(Value::as_str) != Some("9Router"));
    }
}

fn reset_droid(config: &mut Value) {
    if let Some(entries) = config.get_mut("customModels").and_then(Value::as_array_mut) {
        entries.retain(|entry| {
            !entry
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.starts_with("custom:9Router"))
        });
    }
}

fn reset_openclaw(config: &mut Value) {
    remove_nested(config, &["models", "providers", "9router"]);
    if let Some(defaults) = config.pointer_mut("/agents/defaults") {
        if let Some(models) = defaults.get_mut("models").and_then(Value::as_object_mut) {
            models.retain(|key, _| !key.starts_with("9router/"));
            if models.is_empty() {
                defaults.as_object_mut().expect("object").remove("models");
            }
        }
        if defaults
            .pointer("/model/primary")
            .and_then(Value::as_str)
            .is_some_and(|model| model.starts_with("9router/"))
        {
            defaults
                .pointer_mut("/model")
                .and_then(Value::as_object_mut)
                .map(|model| model.remove("primary"));
        }
    }
    if let Some(list) = config.pointer_mut("/agents/list").and_then(Value::as_array_mut) {
        for agent in list {
            if agent
                .get("model")
                .and_then(Value::as_str)
                .is_some_and(|model| model.starts_with("9router/"))
            {
                agent.as_object_mut().map(|object| object.remove("model"));
            }
        }
    }
}

fn reset_opencode(config: &mut Value) {
    remove_nested(config, &["provider", "9router"]);
    if config
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|model| model.starts_with("9router/"))
    {
        config.as_object_mut().expect("object").remove("model");
    }
    if config
        .pointer("/agent/explorer/model")
        .and_then(Value::as_str)
        .is_some_and(|model| model.starts_with("9router/"))
        && let Some(agent) = config.pointer_mut("/agent").and_then(Value::as_object_mut)
    {
        agent.remove("explorer");
        if agent.is_empty() {
            config.as_object_mut().expect("object").remove("agent");
        }
    }
}

fn remove_nested(config: &mut Value, path: &[&str]) {
    let Some((key, rest)) = path.split_first() else { return };
    let Some(object) = config.as_object_mut() else { return };
    if rest.is_empty() {
        object.remove(*key);
        return;
    }
    if rest.len() == 1 {
        if let Some(parent) = object.get_mut(*key).and_then(Value::as_object_mut) {
            parent.remove(rest[0]);
            if parent.is_empty() {
                object.remove(*key);
            }
        }
    } else if let Some(child) = object.get_mut(*key) {
        remove_nested(child, rest);
        if child.as_object().is_some_and(Map::is_empty) {
            object.remove(*key);
        }
    }
}

fn toml_summary(tool: &str, raw: &str) -> Value {
    if tool == "codex" {
        json!({
            "model": toml_value(raw, "", "model"),
            "model_provider": toml_value(raw, "", "model_provider"),
            "model_providers": {
                "9router": {
                    "base_url": toml_value(raw, "model_providers.9router", "base_url"),
                    "name": toml_value(raw, "model_providers.9router", "name")
                }
            },
            "agents": { "default_subagent_model": toml_value(raw, "agents", "default_subagent_model") }
        })
    } else {
        json!({ "openai": { "base_url": toml_value(raw, "openai", "base_url"), "model": toml_value(raw, "openai", "model") } })
    }
}

fn patch_codex_toml(raw: &str, input: &Value) -> Result<(String, String), String> {
    let base_url = normalise_base_url(string_field(input, "baseUrl")?, true);
    let api_key = string_field(input, "apiKey")?;
    let model = string_field(input, "model")?;
    let subagent = input
        .get("subagentModel")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(model);
    let mut output = patch_toml_key(raw, "", "model", &toml_string(model));
    output = patch_toml_key(&output, "", "model_provider", &toml_string("9router"));
    output = patch_toml_section(
        &output,
        "model_providers.9router",
        &[
            ("name", toml_string("9Router")),
            ("base_url", toml_string(&base_url)),
            ("wire_api", toml_string("responses")),
            (
                "http_headers",
                format!("{{ Authorization = {} }}", toml_string(&format!("Bearer {api_key}"))),
            ),
        ],
    );
    output = remove_toml_key(&output, "agents", "subagent");
    output = patch_toml_key(&output, "agents", "default_subagent_model", &toml_string(subagent));
    Ok((output, api_key.to_string()))
}

fn patch_toml_section(raw: &str, section: &str, values: &[(&str, String)]) -> String {
    let mut output = raw.to_string();
    for (key, value) in values {
        output = patch_toml_key(&output, section, key, value);
    }
    output
}

fn patch_toml_key(raw: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
    let header = if section.is_empty() {
        String::new()
    } else {
        format!("[{section}]")
    };
    let section_start = if section.is_empty() {
        Some(0)
    } else {
        lines.iter().position(|line| line.trim() == header)
    };
    let start = match section_start {
        Some(start) => start,
        None => {
            if !lines.is_empty() && !lines.last().is_some_and(String::is_empty) {
                lines.push(String::new());
            }
            lines.push(header);
            lines.len() - 1
        }
    };
    let end = if section.is_empty() {
        lines
            .iter()
            .enumerate()
            .skip(start)
            .find(|(_, line)| line.trim().starts_with('['))
            .map_or(lines.len(), |(i, _)| i)
    } else {
        lines
            .iter()
            .enumerate()
            .skip(start + 1)
            .find(|(_, line)| line.trim().starts_with('['))
            .map_or(lines.len(), |(i, _)| i)
    };
    if let Some(index) = (start..end).find(|index| {
        let line = lines[*index].trim_start();
        line.starts_with(&format!("{key} ")) || line.starts_with(&format!("{key}="))
    }) {
        lines[index] = format!("{key} = {value}");
    } else {
        lines.insert(end, format!("{key} = {value}"));
    }
    format!("{}\n", lines.join("\n"))
}

fn remove_toml_key(raw: &str, section: &str, key: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let header = format!("[{section}]");
    let start = lines.iter().position(|line| line.trim() == header);
    let Some(start) = start else { return raw.to_string() };
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| line.trim().starts_with('['))
        .map_or(lines.len(), |(i, _)| i);
    let mut output = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if index > start && index < end {
            let trimmed = line.trim_start();
            if trimmed.starts_with(&format!("{key} ")) || trimmed.starts_with(&format!("{key}=")) {
                continue;
            }
        }
        output.push(*line);
    }
    format!("{}\n", output.join("\n"))
}

fn remove_toml_install(tool: &str, raw: &str) -> String {
    if tool == "codex" {
        let mut result = remove_toml_section(raw, "model_providers.9router");
        if toml_value(&result, "", "model_provider").as_deref() == Some("9router") {
            result = remove_toml_key(&result, "", "model");
            result = remove_toml_key(&result, "", "model_provider");
        }
        result = remove_toml_key(&result, "agents", "default_subagent_model");
        remove_toml_key(&result, "agents", "subagent")
    } else {
        remove_toml_section(raw, "openai")
    }
}

fn remove_toml_section(raw: &str, section: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let header = format!("[{section}]");
    let Some(start) = lines.iter().position(|line| line.trim() == header) else {
        return raw.to_string();
    };
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, line)| line.trim().starts_with('['))
        .map_or(lines.len(), |(i, _)| i);
    let kept: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(index, _)| *index < start || *index >= end)
        .map(|(_, line)| *line)
        .collect();
    format!("{}\n", kept.join("\n"))
}

fn toml_value(raw: &str, section: &str, key: &str) -> Option<String> {
    let mut current = "";
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            current = trimmed.trim_matches(['[', ']']);
            continue;
        }
        if current == section {
            let Some((name, value)) = trimmed.split_once('=') else {
                continue;
            };
            if name.trim() == key {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn toml_string(value: &str) -> String {
    format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
    )
}

fn upsert_hermes_model(raw: &str, model: &str, base_url: &str) -> String {
    let block = format!(
        "model:\n  default: {}\n  provider: \"custom\"\n  base_url: {}\n  api_key: ${{OPENAI_API_KEY}}\n",
        serde_json::to_string(model).unwrap_or_else(|_| "\"\"".into()),
        serde_json::to_string(base_url).unwrap_or_else(|_| "\"\"".into())
    );
    replace_yaml_block(raw, "model", &block)
}

fn upsert_hermes_named_block(raw: &str, section: &str, role: Option<&str>, model: &str, base_url: &str) -> String {
    let block = if let Some(role) = role {
        format!(
            "  {role}:\n    provider: \"custom\"\n    model: {}\n    base_url: {}\n    api_key: ${{OPENAI_API_KEY}}\n",
            serde_json::to_string(model).unwrap_or_else(|_| "\"\"".into()),
            serde_json::to_string(base_url).unwrap_or_else(|_| "\"\"".into())
        )
    } else {
        format!(
            "delegation:\n  model: {}\n  provider: \"custom\"\n  base_url: {}\n  api_key: ${{OPENAI_API_KEY}}\n",
            serde_json::to_string(model).unwrap_or_else(|_| "\"\"".into()),
            serde_json::to_string(base_url).unwrap_or_else(|_| "\"\"".into())
        )
    };
    if role.is_none() {
        return replace_yaml_block(raw, section, &block);
    }
    let lines: Vec<_> = raw.lines().collect();
    let Some(start) = lines.iter().position(|line| line.trim() == "auxiliary:") else {
        return format!("{}\nauxiliary:\n{block}", raw.trim_end());
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let wanted = format!("  {}:", role.unwrap_or_default());
    let existing = (start + 1..end).find(|index| lines[*index].trim_end() == wanted);
    let replaced_end = existing.map(|role_start| {
        (role_start + 1..end)
            .find(|index| is_yaml_role_start(lines[*index]))
            .unwrap_or(end)
    });
    let mut output = lines[..start].join("\n");
    if !output.is_empty() {
        output.push('\n');
    }
    output.push_str("auxiliary:\n");
    if let Some(role_start) = existing {
        output.push_str(&lines[start + 1..role_start].join("\n"));
        if role_start > start + 1 {
            output.push('\n');
        }
        output.push_str(&block);
        output.push_str(&lines[replaced_end.unwrap_or(end)..end].join("\n"));
    } else {
        output.push_str(&lines[start + 1..end].join("\n"));
        if end > start + 1 && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&block);
    }
    output.push_str(&lines[end..].join("\n"));
    if raw.ends_with('\n') && !output.ends_with('\n') {
        output.push('\n');
    }
    output
}

fn is_yaml_top_level(line: &str) -> bool {
    !line.trim().is_empty() && !line.starts_with([' ', '\t', '#'])
}

fn is_yaml_role_start(line: &str) -> bool {
    line.strip_prefix("  ")
        .is_some_and(|rest| !rest.starts_with([' ', '\t', '#']) && rest.ends_with(':'))
}

fn valid_hermes_profile_name(name: &str) -> bool {
    name.len() <= 64
        && !name.eq_ignore_ascii_case("default")
        && name
            .bytes()
            .enumerate()
            .all(|(index, byte)| byte.is_ascii_alphanumeric() || (index > 0 && matches!(byte, b'_' | b'-')))
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
}

fn valid_hermes_role(role: &str) -> bool {
    !role.is_empty() && role.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn remove_hermes_model(raw: &str) -> String {
    let model = raw.lines().collect::<Vec<_>>();
    let Some(start) = model.iter().position(|line| line.starts_with("model:")) else {
        return raw.to_string();
    };
    let end = (start + 1..model.len())
        .find(|index| {
            let line = model[*index];
            !line.trim().is_empty() && !line.starts_with([' ', '\t', '#'])
        })
        .unwrap_or(model.len());
    if !model[start + 1..end]
        .iter()
        .any(|line| line.trim() == "provider: \"custom\"")
    {
        return raw.to_string();
    }
    let mut output = model[..start].to_vec();
    output.extend_from_slice(&model[end..]);
    output.join("\n").trim_start_matches('\n').to_string() + if raw.ends_with('\n') { "\n" } else { "" }
}

fn remove_hermes_custom_blocks(raw: &str) -> String {
    let mut updated = remove_hermes_model(raw);
    if block_has_custom_provider(&updated, "delegation") {
        updated = remove_yaml_block(&updated, "delegation");
    }
    let lines: Vec<_> = updated.lines().collect();
    let Some(start) = lines.iter().position(|line| line.trim() == "auxiliary:") else {
        return updated;
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let mut kept = Vec::new();
    let mut index = start + 1;
    while index < end {
        if is_yaml_role_start(lines[index]) {
            let role_end = (index + 1..end)
                .find(|next| is_yaml_role_start(lines[*next]))
                .unwrap_or(end);
            if !lines[index + 1..role_end]
                .iter()
                .any(|line| line.trim() == "provider: \"custom\"")
            {
                kept.extend_from_slice(&lines[index..role_end]);
            }
            index = role_end;
        } else {
            kept.push(lines[index]);
            index += 1;
        }
    }
    if kept.iter().all(|line| line.trim().is_empty()) {
        let mut result = lines[..start].join("\n");
        if end < lines.len() {
            if !result.is_empty() {
                result.push('\n');
            }
            result.push_str(&lines[end..].join("\n"));
        }
        return result;
    }
    let mut result = lines[..=start].join("\n");
    result.push('\n');
    result.push_str(&kept.join("\n"));
    if end < lines.len() {
        result.push('\n');
        result.push_str(&lines[end..].join("\n"));
    }
    if raw.ends_with('\n') && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn block_has_custom_provider(raw: &str, key: &str) -> bool {
    let lines: Vec<_> = raw.lines().collect();
    let Some(start) = lines.iter().position(|line| line.starts_with(&format!("{key}:"))) else {
        return false;
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    lines[start + 1..end]
        .iter()
        .any(|line| line.trim() == "provider: \"custom\"")
}

fn remove_yaml_block(raw: &str, key: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let Some(start) = lines.iter().position(|line| line.starts_with(&format!("{key}:"))) else {
        return raw.to_string();
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let mut result = lines[..start].join("\n");
    if end < lines.len() {
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(&lines[end..].join("\n"));
    }
    if raw.ends_with('\n') && !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn replace_yaml_block(raw: &str, key: &str, block: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let start = lines.iter().position(|line| line.starts_with(&format!("{key}:")));
    if let Some(start) = start {
        let end = (start + 1..lines.len())
            .find(|index| {
                let line = lines[*index];
                !line.trim().is_empty() && !line.starts_with([' ', '\t', '#'])
            })
            .unwrap_or(lines.len());
        let mut output = lines[..start].join("\n");
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(block);
        output.push_str(&lines[end..].join("\n"));
        if raw.ends_with('\n') && !output.ends_with('\n') {
            output.push('\n');
        }
        output
    } else if raw.is_empty() {
        block.to_string()
    } else {
        format!("{}\n{block}", raw.trim_end())
    }
}

fn upsert_env(raw: &str, key: &str, value: &str) -> String {
    let replacement = format!("{key}={value}");
    let mut replaced = false;
    let mut lines = Vec::new();
    for line in raw.lines() {
        if line.starts_with(&format!("{key}=")) && !replaced {
            lines.push(replacement.as_str());
            replaced = true;
        } else if !line.starts_with(&format!("{key}=")) {
            lines.push(line);
        }
    }
    if !replaced {
        lines.push(&replacement);
    }
    format!("{}\n", lines.join("\n"))
}

fn hermes_settings(config: &Value) -> Value {
    config.clone()
}

fn hermes_summary(yaml: &str) -> Value {
    json!({
        "model": yaml_value(yaml, "model"),
        "delegation": yaml_value(yaml, "delegation"),
        "auxiliary": yaml_auxiliary(yaml)
    })
}

fn hermes_has_9router(config: &Value) -> bool {
    let model = hermes_settings(config);
    let is_local = |block: &Value| {
        block.get("base_url").and_then(Value::as_str).is_some_and(|url| {
            ["localhost", "127.0.0.1", "0.0.0.0"]
                .iter()
                .any(|host| url.contains(host))
                && block.get("provider").and_then(Value::as_str) == Some("custom")
        })
    };
    is_local(model.get("model").unwrap_or(&Value::Null))
        || is_local(model.get("delegation").unwrap_or(&Value::Null))
        || model
            .get("auxiliary")
            .and_then(Value::as_object)
            .is_some_and(|roles| roles.values().any(is_local))
}

fn yaml_value(yaml: &str, key: &str) -> Value {
    let Some(start) = yaml.lines().position(|line| line.starts_with(&format!("{key}:"))) else {
        return Value::Null;
    };
    let lines: Vec<_> = yaml.lines().collect();
    let end = (start + 1..lines.len())
        .find(|index| !lines[*index].trim().is_empty() && !lines[*index].starts_with([' ', '\t', '#']))
        .unwrap_or(lines.len());
    let mut values = Map::new();
    for line in &lines[start + 1..end] {
        if let Some((name, value)) = line.trim().split_once(':') {
            values.insert(
                name.to_string(),
                json!(value.trim().trim_matches('"').trim_matches('\'')),
            );
        }
    }
    Value::Object(values)
}

fn yaml_auxiliary(yaml: &str) -> Value {
    let lines: Vec<_> = yaml.lines().collect();
    let Some(start) = lines.iter().position(|line| line.trim() == "auxiliary:") else {
        return json!({});
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let mut roles = Map::new();
    let mut index = start + 1;
    while index < end {
        if is_yaml_role_start(lines[index]) {
            let role = lines[index].trim().trim_end_matches(':');
            let role_end = (index + 1..end)
                .find(|next| is_yaml_role_start(lines[*next]))
                .unwrap_or(end);
            let fields = lines[index + 1..role_end]
                .iter()
                .filter_map(|line| {
                    let (key, value) = line.trim().split_once(':')?;
                    Some((
                        key.to_string(),
                        json!(value.trim().trim_matches('"').trim_matches('\'')),
                    ))
                })
                .collect();
            roles.insert(role.to_string(), Value::Object(fields));
            index = role_end;
        } else {
            index += 1;
        }
    }
    Value::Object(roles)
}

fn stored_base_url(tool: &str, config: &Value) -> Option<String> {
    if tool == "copilot" {
        return config
            .as_array()?
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some("9Router"))?
            .pointer("/models/0/url")
            .and_then(Value::as_str)
            .map(|url| url.split("#models.ai.azure.com").next().unwrap_or(url).to_string());
    }
    let pointer = match tool {
        "claude" => "/env/ANTHROPIC_BASE_URL",
        "crush" => "/providers/9router/base_url",
        "droid" => "/customModels/0/baseUrl",
        "kilo" => "/openai-compatible/baseUrl",
        "openclaw" => "/models/providers/9router/baseUrl",
        "opencode" => "/provider/9router/options/baseURL",
        "pi" => "/providers/9router/baseUrl",
        "smelt" => "/baseUrl",
        "codex" => "/model_providers/9router/base_url",
        "codewhale" | "forge" => "/openai/base_url",
        _ => "",
    };
    if pointer.is_empty() {
        if tool == "hermes" {
            return hermes_settings(config)
                .pointer("/model/base_url")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        return None;
    }
    config.pointer(pointer).and_then(Value::as_str).map(str::to_string)
}

fn contains_secret(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, value)| {
            (is_secret_key(key)
                && match value {
                    Value::String(secret) => !secret.is_empty(),
                    Value::Null => false,
                    _ => true,
                })
                || contains_secret(value)
        }),
        Value::Array(items) => items.iter().any(contains_secret),
        _ => false,
    }
}

fn redact_secrets(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter(|(key, _)| !is_secret_key(key))
                .map(|(key, value)| (key.clone(), redact_secrets(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(redact_secrets).collect()),
        _ => value.clone(),
    }
}

fn is_secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.contains("key") || key.contains("token") || key.contains("secret") || key == "authorization"
}

fn requested_models(input: &Value) -> Vec<String> {
    input
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            model
                .as_str()
                .map(str::to_string)
                .or_else(|| model.get("id").and_then(Value::as_str).map(str::to_string))
        })
        .collect()
}

fn model_ids(input: &Value) -> Result<Vec<String>, String> {
    let models = requested_models(input);
    if models.is_empty() {
        let model = string_field(input, "model")?;
        Ok(vec![model.to_string()])
    } else {
        Ok(models)
    }
}

fn string_field<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::trim)
        .ok_or_else(|| format!("{key} is required"))
}

fn normalise_base_url(value: &str, with_v1: bool) -> String {
    let trimmed = value
        .trim()
        .trim_end_matches('/')
        .strip_suffix("/v1")
        .unwrap_or(value.trim().trim_end_matches('/'));
    if with_v1 {
        format!("{trimmed}/v1")
    } else {
        trimmed.to_string()
    }
}

fn parse_jsonc(raw: &str) -> Option<Value> {
    let mut output = String::with_capacity(raw.len());
    let mut in_string = false;
    let mut escaped = false;
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            output.push(ch);
        } else if ch == '/' && chars.get(index + 1) == Some(&'/') {
            index += 2;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            output.push('\n');
        } else if ch == '/' && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                index += 1;
            }
            index = (index + 2).min(chars.len());
        } else if ch == ',' {
            let mut next = index + 1;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            if next == chars.len() || !matches!(chars[next], '}' | ']') {
                output.push(ch);
            }
        } else {
            output.push(ch);
        }
        index += 1;
    }
    serde_json::from_str(&output).ok()
}

async fn read_json_for_update(path: &Path) -> Result<Option<Value>, String> {
    let raw = match fs::read_to_string(path).await {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Existing CLI config could not be read".into()),
    };
    let parsed =
        parse_jsonc(&raw).ok_or_else(|| "Existing CLI config is invalid; refusing to overwrite it".to_string())?;
    if !parsed.is_object() && !parsed.is_array() {
        return Err("Existing CLI config has an unsupported shape".into());
    }
    Ok(Some(parsed))
}

async fn read_text_optional(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path).await {
        Ok(raw) => Ok(Some(raw)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Existing CLI config could not be read".into()),
    }
}

async fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    let text =
        serde_json::to_string_pretty(value).map_err(|_| "CLI config could not be serialized".to_string())? + "\n";
    write_text(path, &text).await
}

async fn write_text(path: &Path, text: &str) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| "Unsafe CLI config path".to_string())?;
    fs::create_dir_all(parent)
        .await
        .map_err(|_| "CLI config directory could not be created".to_string())?;
    backup_existing(path).await?;
    fs::write(path, text)
        .await
        .map_err(|_| "CLI config could not be written".to_string())
}

async fn backup_existing(path: &Path) -> Result<(), String> {
    let metadata = match fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("Existing CLI config could not be inspected".into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Existing CLI config is not a regular file".into());
    }
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ");
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Unsafe CLI config filename".to_string())?;
    let backup = path.with_file_name(format!("{file_name}.{timestamp}.bak"));
    fs::copy(path, backup)
        .await
        .map_err(|_| "Existing CLI config could not be backed up".to_string())?;
    Ok(())
}

async fn has_backup(path: &Path) -> bool {
    let Some(parent) = path.parent() else { return false };
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let prefix = format!("{name}.");
    let mut entries = match fs::read_dir(parent).await {
        Ok(entries) => entries,
        Err(_) => return false,
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            return true;
        }
    }
    false
}

fn display_name(tool: &str) -> &'static str {
    match tool {
        "claude" => "Claude Code",
        "cline" => "Cline",
        "codex" => "Codex",
        "codewhale" => "CodeWhale",
        "copilot" => "GitHub Copilot",
        "crush" => "Crush",
        "deepseek-tui" => "DeepSeek TUI",
        "droid" => "Droid",
        "forge" => "ForgeCode",
        "hermes" => "Hermes",
        "kilo" => "Kilo Code",
        "openclaw" => "OpenClaw",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "smelt" => "Smelt",
        _ => "CLI tool",
    }
}
