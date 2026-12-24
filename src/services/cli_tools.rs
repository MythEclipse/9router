use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use tokio::fs;

const JSON_TOOLS: &[&str] = &[
    "claude",
    "cline",
    "codebuddy",
    "copilot",
    "crush",
    "droid",
    "kilo",
    "openclaw",
    "opencode",
    "pi",
    "smelt",
];
const SUPPORTED_TOOLS: &[&str] = &[
    "claude",
    "cline",
    "codebuddy",
    "codex",
    "codewhale",
    "copilot",
    "crush",
    "deepseek-tui",
    "devin",
    "droid",
    "forge",
    "grok-build",
    "hermes",
    "jcode",
    "kilo",
    "omp",
    "openclaw",
    "opencode",
    "pi",
    "smelt",
];

#[derive(Clone, Debug)]
pub struct CliTools {
    home: PathBuf,
    allow_host_paths: bool,
}

impl CliTools {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            allow_host_paths: false,
        }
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
        Ok(Self {
            home,
            allow_host_paths: true,
        })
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
        if tool == "devin" {
            return Ok(self.devin_status().await);
        }
        let path = self.config_path_for(tool, profile)?;
        let contents = match fs::read_to_string(&path).await {
            Ok(contents) => Some(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("CLI config file could not be read".into()),
        };
        let config = match (tool, contents.as_deref()) {
            ("hermes", Some(yaml)) => hermes_summary(yaml),
            ("codex" | "codewhale" | "forge" | "grok-build" | "jcode", Some(toml)) => toml_summary(tool, toml),
            ("omp", Some(yaml)) => omp_summary(yaml),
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
        } else if tool == "jcode" {
            self.jcode_env_path()
                .ok()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .is_some_and(|env| env.lines().any(|line| line.starts_with("JCODE_9ROUTER_API_KEY=")))
        } else if tool == "omp" {
            contents
                .as_deref()
                .is_some_and(|yaml| yaml.lines().any(|line| line.trim_start().starts_with("apiKey:")))
        } else if tool == "grok-build" {
            contents
                .as_deref()
                .is_some_and(|toml| toml_value(toml, "model.9router", "api_key").is_some_and(|key| !key.is_empty()))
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
            "installed": self.is_installed(tool, &path),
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
            response["has9RouterStt"] = json!(is_hermes_9router_stt(config.get("stt").unwrap_or(&Value::Null)));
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
            "grok-build" => return self.apply_grok_build(input, &path).await,
            "jcode" => return self.apply_jcode(input, &path).await,
            "omp" => return self.apply_omp(input, &path).await,
            "devin" => return Err("Devin settings are detection-only".into()),
            _ => {}
        }
        let existing = read_json_for_update(&path).await?;
        let mut config = existing.unwrap_or_else(|| if tool == "copilot" { json!([]) } else { json!({}) });
        if !config.is_object() && !(tool == "copilot" && config.is_array()) {
            return Err("Existing CLI config is not a JSON object".into());
        }

        match tool {
            "codebuddy" => apply_codebuddy(&mut config, input)?,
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
            "message": if tool == "codebuddy" {
                "CodeBuddy model catalogue written successfully!".to_string()
            } else {
                format!("{} settings applied successfully!", display_name(tool))
            },
            "authPath": path.to_string_lossy(),
        }))
    }

    pub async fn reset(&self, tool: &str) -> Result<Value, String> {
        self.reset_for(tool, None).await
    }

    pub async fn reset_for(&self, tool: &str, profile: Option<&str>) -> Result<Value, String> {
        if tool == "devin" {
            return Err("Devin settings are detection-only".into());
        }
        let path = self.config_path_for(tool, profile)?;
        if tool == "hermes" {
            return self.reset_hermes(&path, profile).await;
        }
        if tool == "codebuddy" {
            let Some(mut config) = read_json_for_update(&path).await? else {
                return Ok(json!({ "success": true, "message": "No settings file to reset" }));
            };
            if let Some(object) = config.as_object_mut() {
                object.remove("models");
            }
            write_json(&path, &config).await?;
            return Ok(json!({ "success": true, "message": "9Router models removed from CodeBuddy" }));
        }
        if tool == "grok-build" {
            let Some(raw) = read_text_optional(&path).await? else {
                return Ok(json!({ "success": true, "message": "No settings file to reset" }));
            };
            write_text(&path, &reset_grok_build_config(&raw)).await?;
            return Ok(json!({ "success": true, "message": "9router model slots removed from Grok Build" }));
        }
        if tool == "jcode" {
            if let Some(raw) = read_text_optional(&path).await? {
                write_text(&path, &remove_jcode_provider(&raw)).await?;
            }
            self.reset_jcode_env().await?;
            return Ok(json!({ "success": true, "message": "9router configuration removed from jcode" }));
        }
        if tool == "omp" {
            let Some(raw) = read_text_optional(&path).await? else {
                return Ok(json!({ "success": true, "message": "No settings file to reset" }));
            };
            write_text(&path, &remove_omp_provider(&raw)).await?;
            return Ok(json!({ "success": true, "message": "9Router settings removed from Oh My Pi" }));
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

    pub async fn codex_profiles(&self) -> Result<Value, String> {
        let directory = self.safe_path(Path::new(".codex"))?;
        let mut entries = match fs::read_dir(directory).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({ "profiles": [] }));
            }
            Err(_) => return Err("Codex profiles could not be read".into()),
        };
        let mut names = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| "Codex profiles could not be read".to_string())?
        {
            let filename = entry.file_name().to_string_lossy().into_owned();
            let Some(name) = codex_profile_name_from_file(&filename) else {
                continue;
            };
            if !valid_codex_profile_name(name) {
                continue;
            }
            let path = self.safe_path(&Path::new(".codex").join(&filename))?;
            let model = fs::read_to_string(path)
                .await
                .ok()
                .map(|raw| codex_profile_model(&raw))
                .unwrap_or_default();
            names.push((name.to_string(), model));
        }
        names.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(json!({
            "profiles": names.into_iter().map(|(name, model)| json!({
                "name": name,
                "model": model,
                "command": format!("codex -p {name}")
            })).collect::<Vec<_>>()
        }))
    }

    pub async fn codex_profile_store(&self, body: &Value) -> Result<Value, String> {
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !valid_codex_profile_name(&name) {
            return Err(
                "Profile name can only contain alphanumeric characters, dashes, underscores and cannot be 'config'"
                    .into(),
            );
        }
        let model = body.get("model").and_then(Value::as_str).unwrap_or("").trim();
        if !valid_codex_model(model) {
            return Err("Invalid model name".into());
        }
        let filename = format!("{name}.config.toml");
        let path = self.safe_path(&Path::new(".codex").join(&filename))?;
        let contents = format!(
            "# codex -p {name}\nmodel = {}\nmodel_provider = \"9router\"\n",
            toml_string(model)
        );
        write_text(&path, &contents).await?;
        Ok(json!({
            "success": true,
            "profile": {
                "name": name,
                "model": model,
                "command": format!("codex -p {name}")
            }
        }))
    }

    pub async fn codex_profile_destroy(&self, body: &Value) -> Result<(u16, Value), String> {
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !valid_codex_profile_name(&name) {
            return Ok((400, json!({ "error": "Invalid profile name" })));
        }
        let path = self.safe_path(&Path::new(".codex").join(format!("{name}.config.toml")))?;
        match fs::symlink_metadata(&path).await {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err("Codex profile is not a regular file".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((404, json!({ "error": "Profile not found" })));
            }
            Err(_) => return Err("Codex profile could not be inspected".into()),
        }
        backup_existing(&path).await?;
        fs::remove_file(path)
            .await
            .map_err(|_| "Codex profile could not be removed".to_string())?;
        Ok((
            200,
            json!({ "success": true, "message": format!("Profile {name} deleted") }),
        ))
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

    async fn devin_status(&self) -> Value {
        let executable = if cfg!(windows) { "devin.exe" } else { "devin" };
        if self.allow_host_paths
            && let Some(path) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|directory| directory.join(executable))
                .find(|path| path.is_file())
        {
            let version = match tokio::time::timeout(
                std::time::Duration::from_secs(3),
                tokio::process::Command::new(path).arg("--version").output(),
            )
            .await
            {
                Ok(Ok(output)) if output.status.success() => String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .next()
                    .map(str::trim)
                    .filter(|version| !version.is_empty())
                    .map(str::to_string),
                _ => None,
            };
            return json!({
                "installed": true,
                "source": "path",
                "version": version,
                "message": "Devin CLI detected. Make sure `devin auth login` has been run."
            });
        }

        let mut candidates = Vec::new();
        if cfg!(windows) {
            let local_app_data = if self.allow_host_paths {
                std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.home.join("AppData/Local"))
            } else {
                self.home.join("AppData/Local")
            };
            candidates.extend([
                local_app_data.join("devin/cli/bin/devin.exe"),
                self.home.join(".local/bin/devin.exe"),
                self.home.join("scoop/shims/devin.exe"),
                local_app_data.join("Programs/devin/devin.exe"),
            ]);
        } else {
            candidates.extend([
                self.home.join(".local/share/devin/bin/devin"),
                self.home.join(".devin/bin/devin"),
                self.home.join(".local/bin/devin"),
            ]);
            if self.allow_host_paths {
                candidates.extend([
                    PathBuf::from("/opt/homebrew/bin/devin"),
                    PathBuf::from("/usr/local/bin/devin"),
                    PathBuf::from("/usr/bin/devin"),
                ]);
            }
        }
        if let Some(path) = candidates.into_iter().find(|path| path.is_file()) {
            return json!({
                "installed": true,
                "source": path.to_string_lossy(),
                "version": null,
                "message": "Devin CLI detected. Make sure `devin auth login` has been run."
            });
        }
        json!({
            "installed": false,
            "message": "Devin CLI is not installed. Install it from https://cli.devin.ai and run `devin auth login`.",
            "installUrl": "https://cli.devin.ai"
        })
    }

    fn is_installed(&self, tool: &str, config_path: &Path) -> bool {
        if config_path.exists() || (self.allow_host_paths && binary_in_path(tool_command(tool))) {
            return true;
        }
        let candidates = match tool {
            "codebuddy" => vec![self.home.join(".codebuddy")],
            "grok-build" => vec![self.home.join(".grok/bin/grok")],
            "jcode" => vec![self.home.join(".jcode")],
            "omp" => vec![
                self.home.join(".omp/agent/agent.db"),
                self.home.join(".omp/agent/models.yml"),
            ],
            _ => Vec::new(),
        };
        candidates.iter().any(|path| path.exists())
    }

    fn xdg_config_dir(&self) -> Result<PathBuf, String> {
        if self.allow_host_paths
            && let Some(path) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            && path.is_absolute()
        {
            return safe_absolute_path(&path);
        }
        self.safe_path(Path::new(".config"))
    }

    fn jcode_env_path(&self) -> Result<PathBuf, String> {
        self.xdg_path(Path::new("jcode/provider-9router.env"))
    }

    fn xdg_path(&self, relative: &Path) -> Result<PathBuf, String> {
        let path = self.xdg_config_dir()?.join(relative);
        let home = std::fs::canonicalize(&self.home).map_err(|_| "Host home directory is unavailable".to_string())?;
        if let Ok(relative) = path.strip_prefix(home) {
            self.safe_path(relative)
        } else {
            safe_absolute_path(&path)
        }
    }

    fn config_path_for(&self, tool: &str, profile: Option<&str>) -> Result<PathBuf, String> {
        let relative = match tool {
            "claude" => ".claude/settings.json",
            "cline" => ".cline/data/globalState.json",
            "codebuddy" => {
                if self.allow_host_paths
                    && let Some(path) = std::env::var_os("ACC_PRODUCT_CONFIG_PATH").map(PathBuf::from)
                {
                    return safe_absolute_path(&path);
                }
                return self.safe_path(Path::new(".codebuddy/product.json"));
            }
            "codex" => ".codex/config.toml",
            "codewhale" => ".codewhale/config.toml",
            "copilot" => ".config/Code/User/chatLanguageModels.json",
            "crush" => return self.xdg_path(Path::new("crush/crush.json")),
            "deepseek-tui" => ".deepseek/config.toml",
            "devin" => return Err("Devin settings are detection-only".into()),
            "droid" => ".factory/settings.json",
            "forge" => ".forge/config.toml",
            "grok-build" => ".grok/config.toml",
            "hermes" => return self.hermes_config_path(profile),
            "jcode" => ".jcode/config.toml",
            "kilo" => ".local/share/kilo/auth.json",
            "omp" => ".omp/agent/models.yml",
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

    async fn reset_jcode_env(&self) -> Result<(), String> {
        let path = self.jcode_env_path()?;
        let Some(raw) = read_text_optional(&path).await? else {
            return Ok(());
        };
        write_text(&path, &remove_jcode_env(&raw)).await
    }

    fn write_omp_credentials(&self, base_url: &str, api_key: &str) -> Result<(), String> {
        let database = self.safe_path(Path::new(".omp/agent/agent.db"))?;
        if !database.is_file() {
            return Ok(());
        }
        let connection = rusqlite::Connection::open_with_flags(&database, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| "Oh My Pi credentials could not be updated".to_string())?;
        let now = chrono::Utc::now().timestamp();
        let data = json!({ "apiKey": api_key, "baseUrl": base_url }).to_string();
        connection
            .execute("DELETE FROM auth_credentials WHERE provider = ?1", ["9router"])
            .map_err(|_| "Oh My Pi credentials could not be updated".to_string())?;
        connection
            .execute(
                "INSERT INTO auth_credentials (provider, credential_type, data, disabled_cause, identity_key, created_at, updated_at) VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5)",
                rusqlite::params!["9router", "api_key", data, now, now],
            )
            .map_err(|_| "Oh My Pi credentials could not be updated".to_string())?;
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

    async fn apply_grok_build(&self, input: &Value, path: &Path) -> Result<Value, String> {
        let base = normalise_base_url(string_field(input, "baseUrl")?, true);
        let api_key = string_field(input, "apiKey")?;
        let model = string_field(input, "model")?;
        let raw = read_text_optional(path).await?.unwrap_or_default();
        let context_window = context_window_for_model(model).unwrap_or(128_000);
        let updated = apply_grok_build_config(&raw, &base, api_key, model, context_window);
        write_text(path, &updated).await?;
        Ok(json!({
            "success": true,
            "message": "Grok Build settings applied successfully!",
            "authPath": path.to_string_lossy(),
            "hasApiKey": !api_key.is_empty(),
        }))
    }

    async fn apply_jcode(&self, input: &Value, path: &Path) -> Result<Value, String> {
        let base = normalise_base_url(string_field(input, "baseUrl")?, true);
        let api_key = string_field(input, "apiKey")?;
        if api_key.contains(['\n', '\r']) {
            return Err("apiKey contains an invalid line break".into());
        }
        let model = input
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.trim().is_empty())
            .unwrap_or("cc/claude-opus-4-7");
        let raw = read_text_optional(path).await?.unwrap_or_default();
        write_text(path, &with_jcode_provider(&raw, &base, model)).await?;

        let env_path = self.jcode_env_path()?;
        let env = read_text_optional(&env_path).await?.unwrap_or_default();
        write_text(&env_path, &upsert_jcode_env(&env, api_key)).await?;
        Ok(json!({
            "success": true,
            "message": "jcode configured successfully. Use: jcode --provider-profile 9router",
            "authPath": path.to_string_lossy(),
        }))
    }

    async fn apply_omp(&self, input: &Value, path: &Path) -> Result<Value, String> {
        let base = normalise_base_url(string_field(input, "baseUrl")?, true);
        let api_key = input.get("apiKey").and_then(Value::as_str).unwrap_or("");
        let raw = read_text_optional(path).await?.unwrap_or_default();
        let updated = with_omp_provider(&raw, &base, api_key);
        write_text(path, &updated).await?;
        if !api_key.is_empty() {
            let _ = self.write_omp_credentials(&base, api_key);
        }
        Ok(json!({
            "success": true,
            "message": "Oh My Pi settings applied successfully!",
            "authPath": path.to_string_lossy(),
            "hasApiKey": !api_key.is_empty(),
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
        let base = normalise_base_url(string_field(input, "baseUrl")?, true);
        let key = input.get("apiKey").and_then(Value::as_str).unwrap_or("");
        if key.contains(['\n', '\r']) || base.contains(['\n', '\r', '"']) {
            return Err("Hermes settings contain an invalid line break".into());
        }
        let selections = hermes_selections(input)?;
        let has_audio = input.get("audio").is_some();
        if selections.iter().all(|(role, _)| role != "default") && !has_audio {
            return Err("baseUrl and model are required".into());
        }
        let audio_enabled = input.pointer("/audio/enabled").is_some_and(truthy);
        let audio_model = input
            .pointer("/audio/model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if audio_enabled && (!valid_hermes_model(audio_model) || audio_model.is_empty()) {
            return Err("audio.model is required when enabling audio transcription".into());
        }
        if truthy(input.get("applyToAll").unwrap_or(&Value::Null)) {
            return self
                .apply_hermes_to_all(
                    &base,
                    key,
                    selections
                        .iter()
                        .find(|(role, _)| role == "default")
                        .map(|(_, model)| model.as_str()),
                )
                .await;
        }
        let raw = read_text_optional(path).await?.unwrap_or_default();
        let mut updated = raw;
        for (role, model) in selections {
            if !valid_hermes_model(&model) {
                return Err("Invalid Hermes model name".into());
            }
            updated = match role.as_str() {
                "default" => upsert_hermes_model(&updated, &model, &base),
                "delegation" => upsert_hermes_named_block(&updated, "delegation", None, &model, &base),
                role if valid_hermes_role(role) => {
                    upsert_hermes_named_block(&updated, "auxiliary", Some(role), &model, &base)
                }
                _ => return Err("Invalid Hermes model role".into()),
            };
        }
        if has_audio {
            if audio_enabled {
                updated = upsert_hermes_stt(&updated, audio_model, &base);
            } else if is_hermes_9router_stt(&yaml_stt(&updated)) {
                updated = remove_hermes_stt(&updated);
            }
        }
        write_text(path, &updated).await?;
        if !key.is_empty() {
            let env_path = self.hermes_env_path(profile)?;
            let env = read_text_optional(&env_path).await?.unwrap_or_default();
            write_text(&env_path, &upsert_env(&env, "OPENAI_API_KEY", key)).await?;
        }
        Ok(json!({
            "success": true,
            "message": if profile.unwrap_or("default") == "default" {
                "Hermes settings applied successfully!".to_string()
            } else {
                format!("Hermes settings applied to profile \"{}\"!", profile.unwrap_or_default())
            },
            "profile": profile.unwrap_or("default"),
            "stt9Router": is_hermes_9router_stt(&yaml_stt(&updated)),
            "configPath": path.to_string_lossy(),
        }))
    }

    async fn apply_hermes_to_all(
        &self,
        base_url: &str,
        api_key: &str,
        fallback_model: Option<&str>,
    ) -> Result<Value, String> {
        let mut profile_names = vec!["default".to_string()];
        profile_names.extend(self.hermes_profile_names().await?);
        let mut results = Vec::new();
        for name in profile_names {
            let profile = (name != "default").then_some(name.as_str());
            let path = match self.hermes_config_path(profile) {
                Ok(path) => path,
                Err(error) => {
                    results.push(json!({ "profile": name, "status": "failed", "reason": error }));
                    continue;
                }
            };
            let mut yaml = match read_text_optional(&path).await {
                Ok(yaml) => yaml.unwrap_or_default(),
                Err(error) => {
                    results.push(json!({ "profile": name, "status": "failed", "reason": error }));
                    continue;
                }
            };
            let main = yaml_value(&yaml, "model");
            let model = main
                .get("default")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty());
            let provider = main.get("provider").and_then(Value::as_str).unwrap_or("unknown");
            if let Some(model) = model.filter(|_| provider == "custom") {
                yaml = upsert_hermes_model(&yaml, model, base_url);
                let delegation = yaml_value(&yaml, "delegation");
                if delegation.get("provider").and_then(Value::as_str) == Some("custom")
                    && let Some(model) = delegation.get("model").and_then(Value::as_str)
                {
                    yaml = upsert_hermes_named_block(&yaml, "delegation", None, model, base_url);
                }
                for (role, config) in yaml_auxiliary(&yaml)
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, config)| config.get("provider").and_then(Value::as_str) == Some("custom"))
                {
                    if let Some(model) = config.get("model").and_then(Value::as_str) {
                        yaml = upsert_hermes_named_block(&yaml, "auxiliary", Some(role), model, base_url);
                    }
                }
                if let Err(error) = write_text(&path, &yaml).await {
                    results.push(json!({ "profile": name, "status": "failed", "reason": error }));
                    continue;
                }
                if !api_key.is_empty()
                    && let Ok(env_path) = self.hermes_env_path(profile)
                {
                    let env = read_text_optional(&env_path).await?.unwrap_or_default();
                    if let Err(error) = write_text(&env_path, &upsert_env(&env, "OPENAI_API_KEY", api_key)).await {
                        results.push(json!({ "profile": name, "status": "failed", "reason": error }));
                        continue;
                    }
                }
                results.push(json!({ "profile": name, "status": "updated", "model": model }));
            } else if model.is_some() {
                results.push(json!({
                    "profile": name,
                    "status": "skipped",
                    "reason": format!("main model uses provider \"{provider}\" — configure this profile individually")
                }));
            } else if let Some(model) = fallback_model {
                yaml = upsert_hermes_model(&yaml, model, base_url);
                if let Err(error) = write_text(&path, &yaml).await {
                    results.push(json!({ "profile": name, "status": "failed", "reason": error }));
                    continue;
                }
                if !api_key.is_empty()
                    && let Ok(env_path) = self.hermes_env_path(profile)
                {
                    let env = read_text_optional(&env_path).await?.unwrap_or_default();
                    if let Err(error) = write_text(&env_path, &upsert_env(&env, "OPENAI_API_KEY", api_key)).await {
                        results.push(json!({ "profile": name, "status": "failed", "reason": error }));
                        continue;
                    }
                }
                results.push(json!({ "profile": name, "status": "updated", "model": model }));
            } else {
                results.push(json!({
                    "profile": name,
                    "status": "skipped",
                    "reason": "no main model configured"
                }));
            }
        }
        let updated = results.iter().filter(|result| result["status"] == "updated").count();
        let skipped = results.len() - updated;
        Ok(json!({
            "success": updated > 0,
            "bulk": true,
            "results": results,
            "updated": updated,
            "skipped": skipped,
            "message": format!("Updated endpoint on {updated} profile(s)")
        }))
    }

    async fn reset_hermes(&self, path: &Path, profile: Option<&str>) -> Result<Value, String> {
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
        Ok(json!({
            "success": true,
            "profile": profile.unwrap_or("default"),
            "removed": { "stt": is_hermes_9router_stt(&yaml_stt(&raw)) },
            "message": "9Router model blocks removed"
        }))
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

fn apply_codebuddy(config: &mut Value, input: &Value) -> Result<(), String> {
    string_field(input, "baseUrl")?;
    let requested = input
        .get("models")
        .and_then(Value::as_array)
        .filter(|models| !models.is_empty())
        .ok_or_else(|| "models are required".to_string())?;
    let prior_models: Map<String, Value> = config
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| Some((model.get("id")?.as_str()?.to_string(), model.clone())))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let models = requested
        .iter()
        .filter_map(|requested| {
            if let Some(entry) = requested.as_object() {
                let id = entry.get("id")?.as_str()?;
                if !seen.insert(id.to_string()) {
                    return None;
                }
                let mut entry = entry.clone();
                entry.insert("isDefault".into(), json!(seen.len() == 1));
                return Some(Value::Object(entry));
            }
            let id = requested.as_str()?.trim();
            if id.is_empty() || !seen.insert(id.to_string()) {
                return None;
            }
            let prior = prior_models.get(id).and_then(Value::as_object);
            let provider = id.split_once('/').map(|(provider, _)| provider).unwrap_or(id);
            let model_id = id.split_once('/').map(|(_, model)| model).unwrap_or(id);
            let registry_model = crate::services::gateway::providers::find(provider)
                .and_then(|provider| {
                    crate::services::gateway::providers::models(provider)
                        .iter()
                        .find(|model| model.get("id").and_then(Value::as_str) == Some(model_id))
                });
            let context_window = prior
                .and_then(|model| model.get("contextWindow"))
                .and_then(|context| context.get("defaultLength"))
                .or_else(|| prior.and_then(|model| model.get("maxInputTokens")))
                .or_else(|| registry_model.and_then(|model| model.get("contextLength")))
                .and_then(Value::as_u64)
                .filter(|value| *value > 0)
                .unwrap_or(176_000);
            let output_window = prior
                .and_then(|model| model.get("maxOutputTokens"))
                .or_else(|| registry_model.and_then(|model| model.get("maxOutputTokens")))
                .and_then(Value::as_u64)
                .filter(|value| *value > 0)
                .unwrap_or(24_000);
            Some(json!({
                "id": id,
                "name": prior.and_then(|model| model.get("name")).and_then(Value::as_str)
                    .or_else(|| registry_model.and_then(|model| model.get("name")).and_then(Value::as_str))
                    .unwrap_or(id),
                "credits": prior.and_then(|model| model.get("credits")).and_then(Value::as_str).unwrap_or("unknown"),
                "maxInputTokens": context_window,
                "maxOutputTokens": output_window,
                "supportsToolCall": prior.and_then(|model| model.get("supportsToolCall")).and_then(Value::as_bool).unwrap_or(true),
                "supportsImages": prior.and_then(|model| model.get("supportsImages")).and_then(Value::as_bool).unwrap_or(false),
                "supportsReasoning": prior.and_then(|model| model.get("supportsReasoning")).and_then(Value::as_bool).unwrap_or(false),
                "isDefault": seen.len() == 1
            }))
        })
        .collect::<Vec<_>>();
    if models.is_empty() {
        return Err("models are required".into());
    }
    config
        .as_object_mut()
        .expect("validated JSON object")
        .insert("models".into(), Value::Array(models));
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
    } else if tool == "grok-build" {
        json!({
            "models": { "default": toml_value(raw, "models", "default") },
            "model": {
                "model": toml_value(raw, "model.9router", "model"),
                "base_url": toml_value(raw, "model.9router", "base_url"),
                "name": toml_value(raw, "model.9router", "name")
            }
        })
    } else if tool == "jcode" {
        json!({
            "providers": {
                "9router": {
                    "base_url": toml_value(raw, "providers.9router", "base_url"),
                    "default_model": toml_value(raw, "providers.9router", "default_model"),
                    "env_file": toml_value(raw, "providers.9router", "env_file")
                }
            }
        })
    } else {
        json!({ "openai": { "base_url": toml_value(raw, "openai", "base_url"), "model": toml_value(raw, "openai", "model") } })
    }
}

fn omp_summary(raw: &str) -> Value {
    json!({
        "yaml": redact_omp_api_key(raw),
        "has9Router": omp_has_install(raw)
    })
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

fn context_window_for_model(model: &str) -> Option<u64> {
    let (provider_name, model_id) = model.split_once('/').unwrap_or((model, model));
    let provider = crate::services::gateway::providers::find(provider_name)?;
    crate::services::gateway::providers::models(provider)
        .iter()
        .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(model_id))?
        .get("contextLength")
        .and_then(Value::as_u64)
}

fn apply_grok_build_config(raw: &str, base_url: &str, api_key: &str, model: &str, context_window: u64) -> String {
    let marker = raw
        .lines()
        .any(|line| line.trim_start().starts_with("# 9router-prev-default ="));
    let mut output = raw.to_string();
    if !marker
        && let Some(previous) = toml_value(raw, "models", "default")
        && previous != "9router"
    {
        output = format!("# 9router-prev-default = {}\n{}", toml_string(&previous), output);
    }
    output = remove_toml_section(&output, "model.9router");
    let block = format!(
        "[model.9router]\nmodel = {}\nbase_url = {}\nname = \"9Router\"\ndescription = \"Routed via 9Router gateway\"\napi_backend = \"chat_completions\"\napi_key = {}\ncontext_window = {context_window}\n",
        toml_string(model),
        toml_string(base_url),
        toml_string(api_key),
    );
    output = format!("{}\n{block}", output.trim_end());
    output = patch_toml_key(&output, "models", "default", &toml_string("9router"));
    output
}

fn reset_grok_build_config(raw: &str) -> String {
    let mut previous = "grok-build".to_string();
    let mut lines = Vec::new();
    for line in raw.lines() {
        if let Some(value) = line.trim().strip_prefix("# 9router-prev-default =") {
            previous = value.trim().trim_matches('"').to_string();
        } else {
            lines.push(line);
        }
    }
    let mut output = lines.join("\n");
    if toml_value(&output, "models", "default").as_deref() == Some("9router") {
        output = patch_toml_key(&output, "models", "default", &toml_string(&previous));
    }
    output = remove_toml_section(&output, "model.9router");
    while output.contains("\n\n\n") {
        output = output.replace("\n\n\n", "\n\n");
    }
    output
}

fn with_jcode_provider(raw: &str, base_url: &str, model: &str) -> String {
    let cleaned = remove_jcode_provider(raw);
    let cleaned = cleaned.trim_end();
    let block = format!(
        "[providers.9router]\ntype = \"openai-compatible\"\nbase_url = {}\nauth = \"bearer\"\napi_key_env = \"JCODE_9ROUTER_API_KEY\"\nenv_file = \"provider-9router.env\"\ndefault_model = {}\nrequires_api_key = true\n",
        toml_string(base_url),
        toml_string(model)
    );
    if cleaned.is_empty() {
        block
    } else {
        format!("{cleaned}\n\n{block}")
    }
}

fn remove_jcode_provider(raw: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let Some(start) = lines.iter().position(|line| line.trim() == "[providers.9router]") else {
        return raw.to_string();
    };
    let end = (start + 1..lines.len())
        .find(|index| lines[*index].trim_start().starts_with('['))
        .unwrap_or(lines.len());
    lines[..start]
        .iter()
        .chain(lines[end..].iter())
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_jcode_env(raw: &str) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'').to_string();
        if let Some((_, previous)) = env.iter_mut().find(|(existing, _)| existing == key) {
            *previous = value;
        } else {
            env.push((key.to_string(), value));
        }
    }
    env
}

fn serialise_jcode_env(env: &[(String, String)]) -> String {
    let entries = env
        .iter()
        .map(|(key, value)| format!("{key}=\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join("\n");
    format!("# jcode provider environment variables\n{entries}\n")
}

fn upsert_jcode_env(raw: &str, api_key: &str) -> String {
    let mut env = parse_jcode_env(raw);
    if let Some((_, value)) = env.iter_mut().find(|(key, _)| key == "JCODE_9ROUTER_API_KEY") {
        *value = api_key.to_string();
    } else {
        env.push(("JCODE_9ROUTER_API_KEY".into(), api_key.to_string()));
    }
    serialise_jcode_env(&env)
}

fn remove_jcode_env(raw: &str) -> String {
    let mut env = parse_jcode_env(raw);
    env.retain(|(key, _)| key != "JCODE_9ROUTER_API_KEY");
    serialise_jcode_env(&env)
}

fn with_omp_provider(raw: &str, base_url: &str, api_key: &str) -> String {
    let cleaned = remove_omp_provider(raw);
    let block = format!(
        "  9router:\n    baseUrl: {}\n    apiKey: {}\n    api: openai-completions\n    authHeader: true\n    disableStrictTools: true\n    discovery:\n      type: proxy",
        yaml_quote(base_url),
        yaml_quote(api_key)
    );
    if !cleaned.trim().is_empty() {
        let mut lines: Vec<String> = cleaned.lines().map(str::to_string).collect();
        if let Some(index) = lines.iter().position(|line| line.trim_start() == "providers:") {
            lines.insert(index + 1, block);
            return format!("{}\n", lines.join("\n"));
        }
        return format!("{}\n\nproviders:\n{block}\n", cleaned.trim_end());
    }
    format!("providers:\n{block}\n")
}

fn remove_omp_provider(raw: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let mut kept = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let depth = line.len() - line.trim_start().len();
        let is_provider = line
            .trim()
            .strip_prefix("9router:")
            .is_some_and(|tail| tail.trim().is_empty());
        if !is_provider {
            kept.push(line);
            index += 1;
            continue;
        }
        index += 1;
        while index < lines.len() {
            let next = lines[index];
            let next_depth = next.len() - next.trim_start().len();
            if !next.trim().is_empty() && next_depth <= depth {
                break;
            }
            index += 1;
        }
    }
    kept.join("\n")
}

fn omp_has_install(yaml: &str) -> bool {
    yaml.contains("localhost:20128")
        || yaml
            .lines()
            .any(|line| line.trim() == "9router:" || line.trim() == "9router: #")
}

fn redact_omp_api_key(yaml: &str) -> String {
    yaml.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("apiKey:") {
                let indent = &line[..line.len() - trimmed.len()];
                format!("{indent}apiKey: <redacted>")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if yaml.ends_with('\n') { "\n" } else { "" }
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

fn truthy(value: &Value) -> bool {
    value.as_bool() == Some(true) || value.as_str().is_some_and(|value| matches!(value, "true" | "1"))
}

fn valid_hermes_model(model: &str) -> bool {
    !model.trim().is_empty() && !model.contains(['\r', '\n', '"'])
}

fn hermes_selections(input: &Value) -> Result<Vec<(String, String)>, String> {
    let selections = input
        .get("selections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|selection| {
            let role = selection.get("role").and_then(Value::as_str)?.trim();
            let model = selection.get("model").and_then(Value::as_str)?.trim();
            (!role.is_empty() && !model.is_empty()).then(|| (role.to_string(), model.to_string()))
        })
        .collect::<Vec<_>>();
    if !selections.is_empty() {
        return Ok(selections);
    }
    match input.get("model").and_then(Value::as_str).map(str::trim) {
        Some(model) if !model.is_empty() => Ok(vec![("default".into(), model.to_string())]),
        _ => Ok(Vec::new()),
    }
}

fn valid_codex_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "config"
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn codex_profile_name_from_file(filename: &str) -> Option<&str> {
    if filename == "config.toml" {
        return None;
    }
    filename.strip_suffix(".config.toml").filter(|name| !name.is_empty())
}

fn valid_codex_model(model: &str) -> bool {
    !model.trim().is_empty() && model.len() <= 256 && !model.contains(['\r', '\n', '"'])
}

fn codex_profile_model(raw: &str) -> String {
    raw.lines()
        .find_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            if key.trim() != "model" {
                return None;
            }
            let value = value.trim();
            let quote = value.chars().next()?;
            if !matches!(quote, '"' | '\'') || !value.ends_with(quote) || value.len() < 2 {
                return None;
            }
            let model = &value[1..value.len() - 1];
            (!model.is_empty()).then(|| model.to_string())
        })
        .unwrap_or_default()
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
    if let Some(start) = lines.iter().position(|line| line.trim() == "auxiliary:") {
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
            updated = result;
        } else {
            let mut result = lines[..=start].join("\n");
            result.push('\n');
            result.push_str(&kept.join("\n"));
            if end < lines.len() {
                result.push('\n');
                result.push_str(&lines[end..].join("\n"));
            }
            updated = result;
        }
    }
    if is_hermes_9router_stt(&yaml_stt(&updated)) {
        updated = remove_hermes_stt(&updated);
    }
    if raw.ends_with('\n') && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated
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

fn yaml_stt(yaml: &str) -> Value {
    let lines: Vec<_> = yaml.lines().collect();
    let Some(start) = lines.iter().position(|line| line.starts_with("stt:")) else {
        return Value::Null;
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let block = &lines[start + 1..end];
    let mut direct = Map::new();
    let mut openai = Map::new();
    let mut in_openai = false;
    for line in block {
        if let Some(rest) = line.strip_prefix("  ")
            && !rest.starts_with([' ', '\t'])
            && let Some((key, value)) = rest.split_once(':')
        {
            in_openai = key == "openai" && value.trim().is_empty();
            if !value.trim().is_empty() {
                direct.insert(key.to_string(), json!(yaml_scalar(value)));
            }
        } else if in_openai
            && let Some(rest) = line.strip_prefix("    ")
            && let Some((key, value)) = rest.split_once(':')
            && !value.trim().is_empty()
        {
            openai.insert(key.to_string(), json!(yaml_scalar(value)));
        }
    }
    json!({
        "enabled": direct.get("enabled").cloned().unwrap_or(Value::Null),
        "provider": direct.get("provider").cloned().unwrap_or(Value::Null),
        "model": openai.get("model").cloned().unwrap_or(Value::Null),
        "base_url": openai.get("base_url").cloned().unwrap_or(Value::Null),
        "api_key": openai.get("api_key").cloned().unwrap_or(Value::Null)
    })
}

fn yaml_scalar(value: &str) -> String {
    value.trim().trim_matches('"').trim_matches('\'').to_string()
}

fn is_hermes_9router_stt(stt: &Value) -> bool {
    stt.get("provider").and_then(Value::as_str) == Some("openai")
        && stt
            .get("base_url")
            .and_then(Value::as_str)
            .is_some_and(|url| !url.is_empty())
        && stt.get("api_key").and_then(Value::as_str) == Some("${OPENAI_API_KEY}")
}

fn upsert_hermes_stt(raw: &str, model: &str, base_url: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let start = lines.iter().position(|line| line.starts_with("stt:"));
    let Some(start) = start else {
        let prefix = if raw.is_empty() || raw.ends_with('\n') {
            raw.to_string()
        } else {
            format!("{raw}\n")
        };
        return format!(
            "{prefix}stt:\n  enabled: true\n  provider: \"openai\"\n  openai:\n    model: {}\n    base_url: {}\n    api_key: ${{OPENAI_API_KEY}}\n",
            yaml_quote(model),
            yaml_quote(base_url)
        );
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let mut block = lines[start + 1..end]
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    set_yaml_direct_field(&mut block, "enabled", "true");
    set_yaml_direct_field(&mut block, "provider", "\"openai\"");
    let openai = block.iter().position(|line| line.trim() == "openai:");
    let openai_start = match openai {
        Some(index) => index,
        None => {
            block.push("  openai:".to_string());
            block.len() - 1
        }
    };
    let openai_end = (openai_start + 1..block.len())
        .find(|index| block[*index].starts_with("  ") && !block[*index].starts_with("    "))
        .unwrap_or(block.len());
    set_yaml_nested_field(&mut block, openai_start + 1, openai_end, "model", &yaml_quote(model));
    let openai_end = (openai_start + 1..block.len())
        .find(|index| block[*index].starts_with("  ") && !block[*index].starts_with("    "))
        .unwrap_or(block.len());
    set_yaml_nested_field(
        &mut block,
        openai_start + 1,
        openai_end,
        "base_url",
        &yaml_quote(base_url),
    );
    let openai_end = (openai_start + 1..block.len())
        .find(|index| block[*index].starts_with("  ") && !block[*index].starts_with("    "))
        .unwrap_or(block.len());
    set_yaml_nested_field(&mut block, openai_start + 1, openai_end, "api_key", "${OPENAI_API_KEY}");

    let mut updated = lines[..=start].join("\n");
    if !block.is_empty() {
        updated.push('\n');
        updated.push_str(&block.join("\n"));
    }
    if end < lines.len() {
        updated.push('\n');
        updated.push_str(&lines[end..].join("\n"));
    }
    if raw.ends_with('\n') {
        updated.push('\n');
    }
    updated
}

fn set_yaml_direct_field(lines: &mut Vec<String>, key: &str, value: &str) {
    let prefix = format!("  {key}:");
    if let Some(line) = lines.iter_mut().find(|line| line.starts_with(&prefix)) {
        *line = format!("  {key}: {value}");
    } else {
        let index = lines
            .iter()
            .position(|line| line.starts_with("  ") && !line.starts_with("    "))
            .unwrap_or(lines.len());
        lines.insert(index, format!("  {key}: {value}"));
    }
}

fn set_yaml_nested_field(lines: &mut Vec<String>, start: usize, end: usize, key: &str, value: &str) {
    let prefix = format!("    {key}:");
    if let Some(line) = lines[start..end].iter_mut().find(|line| line.starts_with(&prefix)) {
        *line = format!("    {key}: {value}");
    } else {
        lines.insert(end, format!("    {key}: {value}"));
    }
}

fn yaml_quote(value: &str) -> String {
    format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
    )
}

fn remove_hermes_stt(raw: &str) -> String {
    let lines: Vec<_> = raw.lines().collect();
    let Some(start) = lines.iter().position(|line| line.starts_with("stt:")) else {
        return raw.to_string();
    };
    let end = (start + 1..lines.len())
        .find(|index| is_yaml_top_level(lines[*index]))
        .unwrap_or(lines.len());
    let mut kept = Vec::new();
    let mut index = start + 1;
    while index < end {
        let line = lines[index];
        if line.starts_with("  enabled:") && yaml_scalar(line.split_once(':').map_or("", |(_, value)| value)) == "true"
            || line.starts_with("  provider:")
                && yaml_scalar(line.split_once(':').map_or("", |(_, value)| value)) == "openai"
        {
            index += 1;
            continue;
        }
        if line.trim() == "openai:" {
            let sub_end = (index + 1..end)
                .find(|next| lines[*next].starts_with("  ") && !lines[*next].starts_with("    "))
                .unwrap_or(end);
            for nested in &lines[index + 1..sub_end] {
                let key = nested.trim_start().split_once(':').map(|(key, _)| key).unwrap_or("");
                if !matches!(key, "model" | "base_url" | "api_key") {
                    kept.push(*nested);
                }
            }
            index = sub_end;
            continue;
        }
        kept.push(line);
        index += 1;
    }

    let mut output = lines[..start].to_vec();
    if kept.iter().any(|line| !line.trim().is_empty()) {
        output.push(lines[start]);
        output.extend(kept);
    }
    output.extend_from_slice(&lines[end..]);
    let mut result = output.join("\n");
    if raw.ends_with('\n') && !result.is_empty() {
        result.push('\n');
    }
    result
}

fn hermes_settings(config: &Value) -> Value {
    config.clone()
}

fn hermes_summary(yaml: &str) -> Value {
    json!({
        "model": yaml_value(yaml, "model"),
        "delegation": yaml_value(yaml, "delegation"),
        "auxiliary": yaml_auxiliary(yaml),
        "stt": yaml_stt(yaml)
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
        "grok-build" => "/model/base_url",
        "jcode" => "/providers/9router/base_url",
        "codewhale" | "forge" => "/openai/base_url",
        "omp" => "",
        _ => "",
    };
    if pointer.is_empty() {
        if tool == "omp" {
            return config
                .get("has9Router")
                .and_then(Value::as_bool)
                .filter(|configured| *configured)
                .map(|_| "9router".to_string());
        }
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

fn safe_absolute_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err("Unsafe CLI config path".into());
    }
    let mut current = PathBuf::from(std::path::MAIN_SEPARATOR.to_string());
    let parts: Vec<_> = path.components().collect();
    for (index, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else { continue };
        current.push(name);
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
    Ok(current)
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
        "codebuddy" => "CodeBuddy",
        "codex" => "Codex",
        "codewhale" => "CodeWhale",
        "copilot" => "GitHub Copilot",
        "crush" => "Crush",
        "deepseek-tui" => "DeepSeek TUI",
        "droid" => "Droid",
        "forge" => "ForgeCode",
        "grok-build" => "Grok Build",
        "hermes" => "Hermes",
        "jcode" => "jcode",
        "kilo" => "Kilo Code",
        "omp" => "Oh My Pi",
        "openclaw" => "OpenClaw",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "smelt" => "Smelt",
        _ => "CLI tool",
    }
}

fn tool_command(tool: &str) -> &str {
    match tool {
        "deepseek-tui" => "deepseek",
        "grok-build" => "grok",
        "omp" => "omp",
        _ => tool,
    }
}

fn binary_in_path(binary: &str) -> bool {
    let candidates = if cfg!(windows) {
        vec![format!("{binary}.exe"), format!("{binary}.cmd"), binary.to_string()]
    } else {
        vec![binary.to_string()]
    };
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|directory| candidates.iter().any(|name| directory.join(name).is_file()))
}
