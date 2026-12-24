use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use app::services::cli_tools::CliTools;
use serde_json::{Value, json};

static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);

struct IsolatedHome(PathBuf);

impl IsolatedHome {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("cli-tools-test-homes")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT_HOME.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&root).expect("create isolated test home");
        Self(root)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for IsolatedHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_paths_are_home_relative_and_reject_traversal() {
    let home = IsolatedHome::new();
    let tools = CliTools::new(home.path());

    assert_eq!(
        tools.safe_path(std::path::Path::new(".claude/settings.json")).unwrap(),
        home.path().join(".claude/settings.json")
    );
    assert!(tools.safe_path(std::path::Path::new("../outside.json")).is_err());
    assert!(tools.safe_path(std::path::Path::new("/etc/passwd")).is_err());
    assert!(!CliTools::supports("../../outside"));
}

#[test]
fn integration_test_host_never_uses_the_real_home_directory() {
    let host = CliTools::for_host().expect("isolated CLI host");
    let config = host
        .safe_path(std::path::Path::new(".codex/config.toml"))
        .expect("Codex config path");
    let test_roots = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("cli-tools-integration-test-homes");

    assert!(config.starts_with(test_roots));
    let real_config = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".codex/config.toml");
    assert_ne!(config, real_config);
}

#[cfg(unix)]
#[test]
fn cli_paths_reject_symlinked_config_directories() {
    let home = IsolatedHome::new();
    std::fs::create_dir_all(home.path().join("outside")).unwrap();
    std::os::unix::fs::symlink(home.path().join("outside"), home.path().join(".claude")).unwrap();
    let tools = CliTools::new(home.path());

    assert!(tools.safe_path(std::path::Path::new(".claude/settings.json")).is_err());
}

#[tokio::test]
async fn applying_opencode_merges_existing_config_backs_it_up_and_redacts_secrets() {
    let home = IsolatedHome::new();
    let config_dir = home.path().join(".config/opencode");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("opencode.json");
    let original = json!({
        "provider": { "custom": { "options": { "baseURL": "https://custom.example/v1" } } },
        "plugin": ["operator-plugin"],
        "model": "custom/model"
    });
    std::fs::write(&config_path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();

    let tools = CliTools::new(home.path());
    let result = tools
        .apply(
            "opencode",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "test-secret",
                "models": ["openai/gpt-4o-mini"],
                "activeModel": "openai/gpt-4o-mini"
            }),
        )
        .await
        .unwrap();
    assert_eq!(result["success"], true);

    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(
        written.pointer("/provider/custom/options/baseURL"),
        Some(&json!("https://custom.example/v1"))
    );
    assert_eq!(written["plugin"], json!(["operator-plugin"]));
    assert_eq!(
        written.pointer("/provider/9router/options/baseURL"),
        Some(&json!("http://127.0.0.1:20128/v1"))
    );

    let backups: Vec<_> = std::fs::read_dir(&config_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("opencode.json."))
        .collect();
    assert_eq!(backups.len(), 1);
    assert!(backups[0].file_name().to_string_lossy().ends_with(".bak"));
    let backup: serde_json::Value = serde_json::from_slice(&std::fs::read(backups[0].path()).unwrap()).unwrap();
    assert_eq!(backup, original);

    let status = tools.status("opencode").await.unwrap();
    assert_eq!(status["settings"]["hasApiKey"], true);
    assert!(status["config"].pointer("/provider/9router/options/apiKey").is_none());
    assert!(!status.to_string().contains("test-secret"));
}

#[tokio::test]
async fn invalid_existing_json_is_not_overwritten_or_backed_up() {
    let home = IsolatedHome::new();
    let config_dir = home.path().join(".config/opencode");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("opencode.json");
    std::fs::write(&config_path, "{ invalid json").unwrap();

    let tools = CliTools::new(home.path());
    assert!(
        tools
            .apply(
                "opencode",
                &json!({
                    "baseUrl": "http://127.0.0.1:20128",
                    "apiKey": "test-secret",
                    "models": ["openai/gpt-4o-mini"]
                })
            )
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), "{ invalid json");
    assert_eq!(std::fs::read_dir(config_dir).unwrap().count(), 1);
}

#[tokio::test]
async fn hermes_profiles_write_only_inside_selected_profile_and_back_up_both_files() {
    let home = IsolatedHome::new();
    let profile = home.path().join(".hermes/profiles/work");
    std::fs::create_dir_all(&profile).unwrap();
    let config_path = profile.join("config.yaml");
    let env_path = profile.join(".env");
    let original_yaml = "model:\n  default: \"old/model\"\n  provider: \"openai\"\nother_setting: true\n";
    let original_env = "TELEGRAM_TOKEN=keep-me\nOPENAI_API_KEY=old-key\n";
    std::fs::write(&config_path, original_yaml).unwrap();
    std::fs::write(&env_path, original_env).unwrap();

    let tools = CliTools::new(home.path());
    tools
        .apply(
            "hermes",
            &json!({
                "profile": "work",
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "new-test-key",
                "model": "openai/gpt-4o-mini"
            }),
        )
        .await
        .unwrap();

    let updated_yaml = std::fs::read_to_string(&config_path).unwrap();
    assert!(updated_yaml.contains("default: \"openai/gpt-4o-mini\""));
    assert!(updated_yaml.contains("other_setting: true"));
    assert!(!home.path().join(".hermes/config.yaml").exists());
    let updated_env = std::fs::read_to_string(&env_path).unwrap();
    assert!(updated_env.contains("TELEGRAM_TOKEN=keep-me"));
    assert!(updated_env.contains("OPENAI_API_KEY=new-test-key"));

    let status = tools.status_for("hermes", Some("work")).await.unwrap();
    assert_eq!(status["settings"]["model"]["default"], "openai/gpt-4o-mini");
    assert_eq!(status["settings"]["hasApiKey"], true);
    assert!(!status.to_string().contains("new-test-key"));
    assert_eq!(
        tools.hermes_profiles().await.unwrap()["profiles"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let backups: Vec<_> = std::fs::read_dir(&profile)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
        .collect();
    assert_eq!(backups.len(), 2);
    assert!(backups.iter().any(|entry| {
        std::fs::read_to_string(entry.path())
            .is_ok_and(|contents| contents == original_yaml || contents == original_env)
    }));

    assert!(tools.status_for("hermes", Some("../escape")).await.is_err());
}

#[tokio::test]
async fn applying_pi_merges_requested_models_with_existing_model_metadata() {
    let home = IsolatedHome::new();
    let config_dir = home.path().join(".pi/agent");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("models.json");
    let original = json!({
        "providers": {
            "9router": {
                "models": [{ "id": "openai/gpt-4o-mini", "name": "Existing name", "contextWindow": 64000 }]
            },
            "other": { "baseUrl": "https://other.example/v1" }
        }
    });
    std::fs::write(&config_path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();

    let tools = CliTools::new(home.path());
    tools
        .apply(
            "pi",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "pi-test-key",
                "models": [{ "id": "openai/gpt-4o-mini", "name": "Selected name" }]
            }),
        )
        .await
        .unwrap();

    let updated: serde_json::Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(
        updated.pointer("/providers/9router/models/0/contextWindow"),
        Some(&json!(64000))
    );
    assert_eq!(
        updated.pointer("/providers/9router/models/0/name"),
        Some(&json!("Selected name"))
    );
    assert_eq!(
        updated.pointer("/providers/other/baseUrl"),
        Some(&json!("https://other.example/v1"))
    );
    assert_eq!(
        std::fs::read_dir(config_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        1
    );
}

#[tokio::test]
async fn applying_openclaw_updates_agent_models_and_backs_up_existing_file() {
    let home = IsolatedHome::new();
    let config_dir = home.path().join(".openclaw");
    std::fs::create_dir_all(&config_dir).unwrap();
    let agent_dir = config_dir.join("agents/default");
    std::fs::create_dir_all(&agent_dir).unwrap();
    let config_path = config_dir.join("openclaw.json");
    let original_config = json!({
        "agents": { "list": [{ "id": "default", "agentDir": agent_dir.to_string_lossy() }] },
        "other": true
    });
    std::fs::write(&config_path, serde_json::to_vec_pretty(&original_config).unwrap()).unwrap();
    let models_path = agent_dir.join("models.json");
    let original_models = json!({ "providers": { "other": { "api": "preserved" } } });
    std::fs::write(&models_path, serde_json::to_vec_pretty(&original_models).unwrap()).unwrap();

    let tools = CliTools::new(home.path());
    tools
        .apply(
            "openclaw",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "openclaw-test-key",
                "model": "openai/gpt-4o-mini",
                "agentModels": { "default": "openai/gpt-4.1" }
            }),
        )
        .await
        .unwrap();

    let updated_config: serde_json::Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(updated_config["other"], true);
    let updated_models: serde_json::Value = serde_json::from_slice(&std::fs::read(&models_path).unwrap()).unwrap();
    assert_eq!(
        updated_models.pointer("/providers/other/api"),
        Some(&json!("preserved"))
    );
    assert_eq!(
        updated_models.pointer("/providers/9router/models/0/id"),
        Some(&json!("openai/gpt-4.1"))
    );
    assert_eq!(
        std::fs::read_dir(&agent_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        1
    );
}

#[tokio::test]
async fn codebuddy_updates_only_its_catalogue_and_reset_preserves_other_product_data() {
    let home = IsolatedHome::new();
    let directory = home.path().join(".codebuddy");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("product.json");
    let original = json!({
        "products": ["existing"],
        "models": [{ "id": "openai/gpt-4o-mini", "name": "Existing name", "credits": "2" }]
    });
    std::fs::write(&path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();
    let tools = CliTools::new(home.path());

    tools
        .apply(
            "codebuddy",
            &json!({ "baseUrl": "http://127.0.0.1:20128", "models": ["openai/gpt-4o-mini"] }),
        )
        .await
        .unwrap();
    let updated: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(updated["products"], json!(["existing"]));
    assert_eq!(updated["models"][0]["name"], "Existing name");
    assert_eq!(updated["models"][0]["isDefault"], true);
    assert_eq!(
        std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        1
    );

    tools.reset("codebuddy").await.unwrap();
    let reset: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(reset, json!({ "products": ["existing"] }));
}

#[tokio::test]
async fn grok_build_apply_and_reset_restore_prior_default_without_losing_other_config() {
    let home = IsolatedHome::new();
    let directory = home.path().join(".grok");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("config.toml");
    let original = "[models]\ndefault = \"grok-3\"\n\n[ui]\ntheme = \"dark\"\n";
    std::fs::write(&path, original).unwrap();
    let tools = CliTools::new(home.path());

    let response = tools
        .apply(
            "grok-build",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "grok-test-key",
                "model": "openai/gpt-4o-mini"
            }),
        )
        .await
        .unwrap();
    assert!(!response.to_string().contains("grok-test-key"));
    let applied = std::fs::read_to_string(&path).unwrap();
    assert!(applied.contains("# 9router-prev-default = \"grok-3\""));
    assert!(applied.contains("[model.9router]"));
    assert!(applied.contains("theme = \"dark\""));
    assert!(applied.contains("api_key = \"grok-test-key\""));
    assert_eq!(
        std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        1
    );

    tools.reset("grok-build").await.unwrap();
    let reset = std::fs::read_to_string(path).unwrap();
    assert!(reset.contains("default = \"grok-3\""));
    assert!(reset.contains("theme = \"dark\""));
    assert!(!reset.contains("[model.9router]"));
}

#[tokio::test]
async fn jcode_preserves_existing_env_values_and_reset_removes_only_its_entries() {
    let home = IsolatedHome::new();
    let config_dir = home.path().join(".jcode");
    let env_dir = home.path().join(".config/jcode");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&env_dir).unwrap();
    let config_path = config_dir.join("config.toml");
    let env_path = env_dir.join("provider-9router.env");
    std::fs::write(&config_path, "[providers.other]\ntype = \"native\"\n").unwrap();
    std::fs::write(&env_path, "OTHER_KEY=keep-me\nJCODE_9ROUTER_API_KEY=old-key\n").unwrap();
    let tools = CliTools::new(home.path());

    tools
        .apply(
            "jcode",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "jcode-test-key",
                "model": "openai/gpt-4o-mini"
            }),
        )
        .await
        .unwrap();
    let config = std::fs::read_to_string(&config_path).unwrap();
    assert!(config.contains("[providers.other]"));
    assert!(config.contains("[providers.9router]"));
    let env = std::fs::read_to_string(&env_path).unwrap();
    assert!(env.contains("OTHER_KEY=\"keep-me\""));
    assert!(env.contains("JCODE_9ROUTER_API_KEY=\"jcode-test-key\""));
    assert!(!env.contains("old-key"));

    tools.reset("jcode").await.unwrap();
    assert!(
        std::fs::read_to_string(&config_path)
            .unwrap()
            .contains("[providers.other]")
    );
    let env = std::fs::read_to_string(&env_path).unwrap();
    assert!(env.contains("OTHER_KEY=\"keep-me\""));
    assert!(!env.contains("JCODE_9ROUTER_API_KEY"));
}

#[tokio::test]
async fn omp_merges_provider_yaml_without_creating_a_missing_credentials_database() {
    let home = IsolatedHome::new();
    let directory = home.path().join(".omp/agent");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("models.yml");
    std::fs::write(&path, "providers:\n  other:\n    baseUrl: https://other.example/v1\n").unwrap();
    let tools = CliTools::new(home.path());

    let response = tools
        .apply(
            "omp",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "omp-test-key"
            }),
        )
        .await
        .unwrap();
    assert!(!response.to_string().contains("omp-test-key"));
    let yaml = std::fs::read_to_string(&path).unwrap();
    assert!(yaml.contains("other.example"));
    assert!(yaml.contains("9router"));
    assert!(yaml.contains("omp-test-key"));
    assert!(!directory.join("agent.db").exists());
    assert_eq!(
        std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        1
    );
}

#[tokio::test]
async fn omp_updates_its_existing_credentials_row_without_replacing_other_providers() {
    let home = IsolatedHome::new();
    let directory = home.path().join(".omp/agent");
    std::fs::create_dir_all(&directory).unwrap();
    let database = rusqlite::Connection::open(directory.join("agent.db")).unwrap();
    database
        .execute_batch(
            "CREATE TABLE auth_credentials (
                provider TEXT,
                credential_type TEXT,
                data TEXT,
                disabled_cause TEXT,
                identity_key TEXT,
                created_at INTEGER,
                updated_at INTEGER
            );
            INSERT INTO auth_credentials
                (provider, credential_type, data, created_at, updated_at)
            VALUES ('other', 'api_key', '{}', 1, 1);",
        )
        .unwrap();
    drop(database);

    let tools = CliTools::new(home.path());
    let response = tools
        .apply(
            "omp",
            &json!({
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "omp-db-test-key"
            }),
        )
        .await
        .unwrap();
    assert!(!response.to_string().contains("omp-db-test-key"));

    let database = rusqlite::Connection::open(directory.join("agent.db")).unwrap();
    let credentials: String = database
        .query_row(
            "SELECT data FROM auth_credentials WHERE provider = '9router'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let credentials: Value = serde_json::from_str(&credentials).unwrap();
    assert_eq!(credentials["apiKey"], "omp-db-test-key");
    let other_providers: i64 = database
        .query_row(
            "SELECT COUNT(*) FROM auth_credentials WHERE provider = 'other'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(other_providers, 1);
}

#[tokio::test]
async fn codex_profiles_validate_names_backup_replacements_and_delete_safely() {
    let home = IsolatedHome::new();
    let directory = home.path().join(".codex");
    std::fs::create_dir_all(&directory).unwrap();
    let tools = CliTools::new(home.path());

    assert!(
        tools
            .codex_profile_store(&json!({ "name": "../escape", "model": "openai/gpt-4o-mini" }))
            .await
            .is_err()
    );
    tools
        .codex_profile_store(&json!({ "name": "Work", "model": "openai/gpt-4o-mini" }))
        .await
        .unwrap();
    tools
        .codex_profile_store(&json!({ "name": "work", "model": "openai/gpt-4.1" }))
        .await
        .unwrap();

    let profile = std::fs::read_to_string(directory.join("work.config.toml")).unwrap();
    assert!(profile.contains("model = \"openai/gpt-4.1\""));
    assert_eq!(
        std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        1
    );
    let listed = tools.codex_profiles().await.unwrap();
    assert_eq!(listed["profiles"][0]["name"], "work");
    assert_eq!(
        tools.codex_profile_destroy(&json!({ "name": "work" })).await.unwrap().0,
        200
    );
    assert!(!directory.join("work.config.toml").exists());
    assert_eq!(
        std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .count(),
        2
    );
}

#[tokio::test]
async fn hermes_audio_and_bulk_updates_only_touch_owned_custom_profiles() {
    let home = IsolatedHome::new();
    let default_dir = home.path().join(".hermes");
    let profile_dir = default_dir.join("profiles/work");
    std::fs::create_dir_all(&profile_dir).unwrap();
    std::fs::write(
        default_dir.join("config.yaml"),
        "model:\n  default: \"old/model\"\n  provider: \"custom\"\n",
    )
    .unwrap();
    std::fs::write(
        profile_dir.join("config.yaml"),
        "model:\n  default: \"foreign/model\"\n  provider: \"openai\"\n",
    )
    .unwrap();
    let tools = CliTools::new(home.path());

    let response = tools
        .apply(
            "hermes",
            &json!({
                "profile": "default",
                "baseUrl": "http://127.0.0.1:20128",
                "apiKey": "hermes-test-key",
                "model": "openai/gpt-4o-mini",
                "audio": { "enabled": true, "model": "openai/whisper-1" }
            }),
        )
        .await
        .unwrap();
    assert_eq!(response["stt9Router"], true);
    let default_yaml = std::fs::read_to_string(default_dir.join("config.yaml")).unwrap();
    assert!(default_yaml.contains("provider: \"openai\""));
    assert!(default_yaml.contains("whisper-1"));
    assert!(!default_yaml.contains("hermes-test-key"));

    let bulk = tools
        .apply(
            "hermes",
            &json!({
                "applyToAll": true,
                "baseUrl": "http://127.0.0.1:20129",
                "apiKey": "bulk-test-key",
                "model": "openai/gpt-4.1"
            }),
        )
        .await
        .unwrap();
    assert_eq!(bulk["bulk"], true);
    assert_eq!(bulk["updated"], 1);
    assert_eq!(bulk["results"][1]["status"], "skipped");
    let default_yaml = std::fs::read_to_string(default_dir.join("config.yaml")).unwrap();
    let profile_yaml = std::fs::read_to_string(profile_dir.join("config.yaml")).unwrap();
    assert!(default_yaml.contains("http://127.0.0.1:20129"));
    assert!(profile_yaml.contains("provider: \"openai\""));
    assert!(profile_yaml.contains("foreign/model"));

    tools.reset_for("hermes", Some("default")).await.unwrap();
    let reset_yaml = std::fs::read_to_string(default_dir.join("config.yaml")).unwrap();
    assert!(!reset_yaml.contains("stt:"));
    assert!(!reset_yaml.contains("9router"));
}

#[tokio::test]
async fn devin_detection_checks_only_isolated_paths_and_never_runs_the_cli() {
    let home = IsolatedHome::new();
    let binary = home.path().join(".local/bin/devin");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, "not an executable").unwrap();
    let tools = CliTools::new(home.path());

    let status = tools.status_for("devin", None).await.unwrap();
    assert_eq!(status["installed"], true);
    assert_eq!(status["version"], Value::Null);
    assert!(tools.apply("devin", &json!({})).await.is_err());
}
