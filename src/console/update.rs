use laravel::console::{Console, command};
use serde_json::json;

use crate::services::update;

/// Check for or install the latest 9router GitHub release.
#[command("update")]
pub async fn update_cmd(
    /// Only check whether a newer release is available.
    #[arg(long)]
    check: bool,
    /// Reinstall even when already at or ahead of the target version.
    #[arg(long)]
    force: bool,
    /// Install a specific release tag (e.g. v38.22.7).
    #[arg(long)]
    version: Option<String>,
    /// Emit machine-readable JSON output.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let current = env!("CARGO_PKG_VERSION");

    if check {
        let client = match update::build_client() {
            Ok(client) => client,
            Err(error) => {
                if json {
                    console.line(json!({ "ok": false, "currentVersion": current, "error": error }).to_string());
                } else {
                    console.line(format!("Update check failed: {error}"));
                }
                return Ok(1);
            }
        };
        let latest = update::latest_tag(&client)
            .await
            .map(|tag| tag.trim_start_matches('v').to_string());
        let has_update = latest
            .as_deref()
            .is_some_and(|l| update::compare_semver(l, current) > 0);
        if json {
            console.line(
                json!({
                    "currentVersion": current,
                    "latestVersion": latest,
                    "hasUpdate": has_update,
                    "releaseUrl": latest.as_deref().map(update::release_url),
                })
                .to_string(),
            );
        } else if let Some(latest_ver) = latest {
            if has_update {
                console.line(format!(
                    "Update available: v{current} -> v{latest_ver} (run `9router update` to install)"
                ));
            } else {
                console.line(format!("9router v{current} is up to date (latest: v{latest_ver})"));
            }
        } else {
            console.line(format!("9router v{current} (could not reach GitHub Releases)"));
        }
        return Ok(0);
    }

    match update::run(force, version).await {
        Ok(outcome) => {
            if json {
                console.line(
                    json!({
                        "updated": outcome.updated,
                        "currentVersion": outcome.current_version,
                        "targetVersion": outcome.target_tag,
                        "targetTriple": outcome.target_triple,
                        "installedPath": outcome.installed_path.map(|p| p.display().to_string()),
                    })
                    .to_string(),
                );
            } else if outcome.updated {
                let where_str = outcome
                    .installed_path
                    .map(|p| format!(" at {}", p.display()))
                    .unwrap_or_default();
                console.line(format!(
                    "Updated 9router from v{} to {}{where_str}. Restart 9router to use the new version.",
                    outcome.current_version, outcome.target_tag
                ));
            } else {
                console.line(format!(
                    "Already up to date (v{}; latest is {}).",
                    outcome.current_version, outcome.target_tag
                ));
            }
            Ok(0)
        }
        Err(error) => {
            if json {
                console.line(json!({ "updated": false, "currentVersion": current, "error": error }).to_string());
            } else {
                console.line(format!("Update failed: {error}"));
            }
            Ok(1)
        }
    }
}
