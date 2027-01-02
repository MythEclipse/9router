//! Self-update for the shipped binary and bundled static assets: GitHub Releases
//! version check, SHA-256 verification against `SHA256SUMS.txt`, atomic in-place
//! replacement, and detached relaunch.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use reqwest::header::{AUTHORIZATION, USER_AGENT as USER_AGENT_HEADER};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

/// Default GitHub repository publishing the release archives.
pub const UPDATE_REPO: &str = "MythEclipse/9router";
const USER_AGENT: &str = "9router-updater";
const CACHE_TTL: Duration = Duration::from_secs(3600);
const CHECK_TIMEOUT: Duration = Duration::from_secs(4);

/// Guards concurrent `POST /api/version/update` calls.
pub static UPDATE_LOCK: Mutex<()> = Mutex::const_new(());

static VERSION_CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::const_new(None);

#[derive(Debug, Clone)]
pub struct UpdateOutcome {
    pub updated: bool,
    pub current_version: String,
    pub target_tag: String,
    pub target_triple: String,
    pub installed_path: Option<PathBuf>,
}

/// Configured GitHub repository (`NINEROUTER_REPO` overrides default).
pub fn repo() -> String {
    std::env::var("NINEROUTER_REPO")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| UPDATE_REPO.to_string())
}

fn env_is_truthy(key: &str) -> bool {
    std::env::var(key)
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Suppress automatic update checks in testing or when explicitly disabled.
pub fn checks_disabled() -> bool {
    env_is_truthy("NINEROUTER_DISABLE_UPDATE_CHECK")
        || env_is_truthy("NINEROUTER_SKIP_UPDATE_CHECK")
        || std::env::var("APP_ENV")
            .ok()
            .is_some_and(|v| v.eq_ignore_ascii_case("testing"))
}

/// Normalize a version string into a `v`-prefixed tag.
pub fn normalize_tag(version: &str) -> String {
    let trimmed = version.trim();
    if trimmed.starts_with('v') {
        trimmed.to_string()
    } else {
        format!("v{trimmed}")
    }
}

/// GitHub Release page URL for a given version or tag.
pub fn release_url(tag: &str) -> String {
    format!("https://github.com/{}/releases/tag/{}", repo(), normalize_tag(tag))
}

/// Compare dotted versions: `1` when `a > b`, `-1` when `a < b`, `0` when equal.
pub fn compare_semver(a: &str, b: &str) -> i8 {
    let parse = |s: &str| -> [u64; 3] {
        let mut out = [0u64; 3];
        for (i, part) in s.trim().trim_start_matches('v').split('.').take(3).enumerate() {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            out[i] = digits.parse::<u64>().unwrap_or(0);
        }
        out
    };
    let (pa, pb) = (parse(a), parse(b));
    for i in 0..3 {
        match pa[i].cmp(&pb[i]) {
            std::cmp::Ordering::Greater => return 1,
            std::cmp::Ordering::Less => return -1,
            std::cmp::Ordering::Equal => {}
        }
    }
    0
}

/// Release target triple for this build (`NINEROUTER_TARGET` overrides).
pub fn release_target() -> Option<String> {
    if let Ok(t) = std::env::var("NINEROUTER_TARGET") {
        let t = t.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    Some(
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") if cfg!(target_env = "musl") => "x86_64-unknown-linux-musl",
            ("linux", "aarch64") if cfg!(target_env = "musl") => "aarch64-unknown-linux-musl",
            ("linux", "arm") if cfg!(target_env = "musl") => "armv7-unknown-linux-musleabihf",
            ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
            ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
            ("linux", "arm") => "armv7-unknown-linux-gnueabihf",
            ("macos", "x86_64") => "x86_64-apple-darwin",
            ("macos", "aarch64") => "aarch64-apple-darwin",
            ("windows", "x86_64") => "x86_64-pc-windows-msvc",
            ("windows", "aarch64") => "aarch64-pc-windows-msvc",
            _ => return None,
        }
        .to_string(),
    )
}

/// Published release archive filename for a tag and target triple.
pub fn archive_name(tag: &str, target: &str) -> String {
    let ext = if target.contains("windows") { "zip" } else { "tar.gz" };
    format!("9router-{}-{target}.{ext}", normalize_tag(tag))
}

/// Build an HTTP client suitable for GitHub release checks and downloads.
pub fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("cannot build HTTP client: {e}"))
}

fn apply_github_headers(req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let req = req.header(USER_AGENT_HEADER, USER_AGENT);
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        let token = token.trim();
        if !token.is_empty() {
            return req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
    }
    req
}

fn is_valid_semver_tag(tag: &str) -> bool {
    let Some(version) = tag.strip_prefix('v') else {
        return false;
    };
    let core = version.split('-').next().unwrap_or(version);
    core.split('.').count() == 3 && core.split('.').all(|s| !s.is_empty() && s.parse::<u64>().is_ok())
}

/// Latest published release tag (e.g. `v38.22.8`), via redirect first then GitHub API.
pub async fn latest_tag(client: &reqwest::Client) -> Option<String> {
    let repo_name = repo();
    let redirect_url = format!("https://github.com/{repo_name}/releases/latest");
    if let Ok(resp) = apply_github_headers(client.head(&redirect_url)).send().await
        && let Ok(resp) = resp.error_for_status()
        && let Some((_, tag)) = resp.url().path().rsplit_once("/releases/tag/")
    {
        let tag = tag.trim_end_matches('/');
        if is_valid_semver_tag(tag) {
            return Some(tag.to_string());
        }
    }

    let api_url = format!("https://api.github.com/repos/{repo_name}/releases/latest");
    let resp = apply_github_headers(client.get(&api_url)).send().await.ok()?;
    let resp = resp.error_for_status().ok()?;
    let body: Value = resp.json().await.ok()?;
    let tag = body.get("tag_name").and_then(Value::as_str)?;
    is_valid_semver_tag(tag).then(|| tag.to_string())
}

/// `Some(latest_tag)` when a newer release exists, `None` otherwise.
pub async fn check(client: &reqwest::Client, current: &str) -> Option<String> {
    let tag = latest_tag(client).await?;
    (compare_semver(&tag, current) > 0).then_some(tag)
}

/// Cached latest version string (without leading `v`), offline-safe with 4s timeout.
pub async fn cached_latest_version(force_refresh: bool) -> Option<String> {
    let in_testing = std::env::var("APP_ENV")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("testing"));
    if in_testing || (!force_refresh && checks_disabled()) {
        return None;
    }

    tokio::time::timeout(CHECK_TIMEOUT, async {
        let mut cache = VERSION_CACHE.lock().await;
        if !force_refresh && let Some((_, version)) = cache.as_ref().filter(|(at, _)| at.elapsed() < CACHE_TTL) {
            return version.clone();
        }
        let client = build_client().ok()?;
        let version = latest_tag(&client)
            .await
            .map(|tag| tag.trim_start_matches('v').to_string());
        *cache = Some((Instant::now(), version.clone()));
        version
    })
    .await
    .ok()
    .flatten()
}

pub fn read_expected_sum(sums: &str, archive: &str) -> Option<String> {
    for line in sums.lines() {
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name.trim_start_matches('*') == archive {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn verify_archive(sums: &str, archive: &str, bytes: &[u8]) -> Result<(), String> {
    let expected =
        read_expected_sum(sums, archive).ok_or_else(|| format!("SHA256SUMS.txt lists no entry for {archive}"))?;
    let actual = hex_sha256(bytes);
    if actual != expected {
        return Err(format!(
            "checksum mismatch for {archive} (expected {expected}, got {actual})"
        ));
    }
    Ok(())
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create_in(parent: &Path) -> Result<Self, String> {
        let path = parent.join(format!(".9router-update-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).map_err(|e| format!("cannot stage update in {}: {e}", parent.display()))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn download_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let resp = apply_github_headers(client.get(url))
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("download failed: HTTP {}", resp.status().as_u16()));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| format!("download failed: {e}"))
}

fn find_binary_in_dir(dir: &Path, bin_name: &str, depth: usize) -> Option<PathBuf> {
    let direct = dir.join(bin_name);
    if direct.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && let Some(found) = find_binary_in_dir(&path, bin_name, depth - 1)
        {
            return Some(found);
        }
    }
    None
}

fn extract_archive(archive: &Path, dest: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot create extract dir: {e}"))?;
    let bin_name = if cfg!(windows) { "9router.exe" } else { "9router" };

    #[cfg(unix)]
    {
        let status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(dest)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("tar is required to unpack the release archive: {e}"))?;
        if !status.success() {
            return Err(format!("tar could not unpack {}", archive.display()));
        }
    }

    #[cfg(windows)]
    {
        let tar_ok = std::process::Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(dest)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !tar_ok {
            let ps_script = format!(
                "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                archive.display().to_string().replace('\'', "''"),
                dest.display().to_string().replace('\'', "''"),
            );
            let ps_ok = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &ps_script])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !ps_ok {
                return Err(format!("could not unpack {}", archive.display()));
            }
        }
    }

    find_binary_in_dir(dest, bin_name, 2)
        .ok_or_else(|| format!("binary '{bin_name}' not found inside {}", archive.display()))
}

/// Replace `current` with `staged` atomically on the same filesystem.
pub fn replace_binary(staged: &Path, current: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("cannot make staged binary executable: {e}"))?;
    }
    #[cfg(windows)]
    let old = current.with_extension(format!("exe.{}.old", uuid::Uuid::new_v4()));
    #[cfg(windows)]
    std::fs::rename(current, &old).map_err(|e| format!("cannot move running binary: {e}"))?;
    if let Err(e) = std::fs::rename(staged, current) {
        #[cfg(windows)]
        std::fs::rename(&old, current)
            .map_err(|restore| format!("install failed ({e}); restore {} manually: {restore}", old.display()))?;
        return Err(format!("cannot install new binary: {e}"));
    }
    #[cfg(windows)]
    let _ = std::fs::remove_file(&old);
    Ok(())
}

/// Atomically replace bundled `public/` and `CHANGELOG.md` when `install_dir` is a bundle dir.
pub fn sync_bundle_assets(extract_dir: &Path, install_dir: &Path) -> Result<(), String> {
    let is_bundle_dir = install_dir.join("public").is_dir() || install_dir.join("CHANGELOG.md").is_file();
    if !is_bundle_dir {
        return Ok(());
    }

    let extracted_public = extract_dir.join("public");
    if extracted_public.is_dir() {
        let suffix = uuid::Uuid::new_v4().simple();
        let staged_public = install_dir.join(format!(".public.new-{suffix}"));
        let backup_public = install_dir.join(format!(".public.old-{suffix}"));
        let live_public = install_dir.join("public");

        std::fs::rename(&extracted_public, &staged_public).map_err(|e| format!("cannot stage public assets: {e}"))?;

        let had_live = live_public.exists();
        if had_live && let Err(e) = std::fs::rename(&live_public, &backup_public) {
            let _ = std::fs::remove_dir_all(&staged_public);
            return Err(format!("cannot back up existing public assets: {e}"));
        }

        if let Err(e) = std::fs::rename(&staged_public, &live_public) {
            if had_live {
                let _ = std::fs::rename(&backup_public, &live_public);
            }
            let _ = std::fs::remove_dir_all(&staged_public);
            return Err(format!("cannot install new public assets: {e}"));
        }

        if had_live {
            let _ = std::fs::remove_dir_all(&backup_public);
        }
    }

    let extracted_changelog = extract_dir.join("CHANGELOG.md");
    if extracted_changelog.is_file() {
        let staged_changelog = install_dir.join(format!(".CHANGELOG.new-{}", uuid::Uuid::new_v4().simple()));
        std::fs::rename(&extracted_changelog, &staged_changelog)
            .map_err(|e| format!("cannot stage CHANGELOG.md: {e}"))?;
        if let Err(e) = std::fs::rename(&staged_changelog, install_dir.join("CHANGELOG.md")) {
            let _ = std::fs::remove_file(&staged_changelog);
            return Err(format!("cannot install CHANGELOG.md: {e}"));
        }
    }

    Ok(())
}

/// Download, verify, extract, and install a release into the current executable's directory.
pub async fn run(force: bool, requested_tag: Option<String>) -> Result<UpdateOutcome, String> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let target_triple = release_target().ok_or_else(|| "no release archive for this platform".to_string())?;
    let client = build_client()?;

    let explicit = requested_tag
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(normalize_tag);

    let target_tag = match &explicit {
        Some(tag) => tag.clone(),
        None => latest_tag(&client)
            .await
            .ok_or_else(|| "could not resolve the latest release from GitHub".to_string())?,
    };

    if !force && explicit.is_none() && compare_semver(&target_tag, &current_version) <= 0 {
        return Ok(UpdateOutcome {
            updated: false,
            current_version,
            target_tag,
            target_triple,
            installed_path: None,
        });
    }

    let raw_exe = std::env::current_exe().map_err(|e| format!("cannot locate binary: {e}"))?;
    let current_exe = std::fs::canonicalize(&raw_exe).unwrap_or(raw_exe);
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| "cannot locate installation directory".to_string())?
        .to_path_buf();

    let work_dir = TempDirGuard::create_in(&install_dir)?;
    let archive = archive_name(&target_tag, &target_triple);
    let base = format!("https://github.com/{}/releases/download/{target_tag}", repo());

    let manifest = download_bytes(&client, &format!("{base}/SHA256SUMS.txt")).await?;
    let sums = std::str::from_utf8(&manifest).map_err(|_| "invalid SHA256SUMS.txt".to_string())?;
    let bytes = download_bytes(&client, &format!("{base}/{archive}")).await?;
    verify_archive(sums, &archive, &bytes)?;

    let archive_path = work_dir.path().join(&archive);
    tokio::fs::write(&archive_path, bytes)
        .await
        .map_err(|e| format!("cannot write downloaded archive: {e}"))?;

    let extract_dir = work_dir.path().join("extract");
    let extract_dir_for_task = extract_dir.clone();
    let archive_for_task = archive_path.clone();
    let staged_bin = tokio::task::spawn_blocking(move || extract_archive(&archive_for_task, &extract_dir_for_task))
        .await
        .map_err(|e| format!("cannot unpack archive: {e}"))??;

    let bundle_root = staged_bin.parent().unwrap_or(&extract_dir);
    replace_binary(&staged_bin, &current_exe)?;
    sync_bundle_assets(bundle_root, &install_dir)?;

    let mut cache = VERSION_CACHE.lock().await;
    *cache = Some((Instant::now(), Some(target_tag.trim_start_matches('v').to_string())));

    Ok(UpdateOutcome {
        updated: true,
        current_version,
        target_tag,
        target_triple,
        installed_path: Some(current_exe),
    })
}

/// Spawn a detached helper that waits for the current process to exit before relaunching.
pub fn schedule_relaunch(exe: &Path) -> Result<(), String> {
    let args: Vec<std::ffi::OsString> = std::env::args_os()
        .skip(1)
        .filter(|arg| arg != "--skip-update")
        .collect();

    #[cfg(unix)]
    {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c")
            .arg("pid=\"$1\"; shift; i=0; while kill -0 \"$pid\" 2>/dev/null && [ \"$i\" -lt 100 ]; do sleep 0.1; i=$((i+1)); done; exec \"$@\"")
            .arg("_")
            .arg(std::process::id().to_string())
            .arg(exe)
            .args(&args)
            .arg("--skip-update")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("cannot relaunch {}: {e}", exe.display()))
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let mut cmd = std::process::Command::new("cmd");
        let quoted_args: Vec<String> = args
            .iter()
            .map(|a| format!("\"{}\"", a.to_string_lossy().replace('"', "\"\"")))
            .collect();
        let command_line = format!(
            "ping 127.0.0.1 -n 2 >NUL & start \"\" \"{}\" {} --skip-update",
            exe.display(),
            quoted_args.join(" ")
        );
        cmd.args(["/C", &command_line])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("cannot relaunch {}: {e}", exe.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_dotted_versions() {
        assert_eq!(compare_semver("38.22.8", "38.22.7"), 1);
        assert_eq!(compare_semver("v38.22.6", "38.23.0"), -1);
        assert_eq!(compare_semver("1.0.0", "1.0.0"), 0);
        assert_eq!(compare_semver("0.10.0", "0.9.9"), 1);
    }

    #[test]
    fn resolves_published_asset_names() {
        assert_eq!(
            archive_name("v38.22.7", "x86_64-unknown-linux-musl"),
            "9router-v38.22.7-x86_64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(
            archive_name("38.22.7", "x86_64-pc-windows-msvc"),
            "9router-v38.22.7-x86_64-pc-windows-msvc.zip"
        );
        assert!(release_target().is_some());
    }

    #[test]
    fn reads_and_verifies_archive_checksum() {
        let sums = "aaa  other.zip\nBBB *9router-v38.22.7-x86_64-pc-windows-msvc.zip\n";
        assert_eq!(
            read_expected_sum(sums, "9router-v38.22.7-x86_64-pc-windows-msvc.zip").as_deref(),
            Some("bbb")
        );
        assert_eq!(read_expected_sum(sums, "missing.zip"), None);

        let valid = format!("{}  release.tar.gz\n", hex_sha256(b"release"));
        assert!(verify_archive(&valid, "release.tar.gz", b"release").is_ok());
        assert!(verify_archive(&valid, "release.tar.gz", b"corrupt").is_err());
        assert!(verify_archive(&valid, "missing.tar.gz", b"release").is_err());
    }

    #[test]
    fn failed_swap_preserves_installed_binary() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(format!("9router-swap-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root)?;
        let current = root.join("9router");
        let staged = root.join("staged");
        std::fs::write(&current, b"installed")?;
        assert!(replace_binary(&staged, &current).is_err());
        assert_eq!(std::fs::read(&current)?, b"installed");
        std::fs::write(&staged, b"updated")?;
        assert!(replace_binary(&staged, &current).is_ok());
        assert_eq!(std::fs::read(&current)?, b"updated");
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn sync_bundle_assets_swaps_public_and_changelog() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(format!("9router-bundle-test-{}", uuid::Uuid::new_v4().simple()));
        let install_dir = root.join("install");
        let extract_dir = root.join("extract");
        std::fs::create_dir_all(install_dir.join("public"))?;
        std::fs::write(install_dir.join("public/old.txt"), b"old")?;
        std::fs::write(install_dir.join("CHANGELOG.md"), b"# v1")?;
        std::fs::create_dir_all(extract_dir.join("public"))?;
        std::fs::write(extract_dir.join("public/new.txt"), b"new")?;
        std::fs::write(extract_dir.join("CHANGELOG.md"), b"# v2")?;

        assert!(sync_bundle_assets(&extract_dir, &install_dir).is_ok());
        assert!(install_dir.join("public/new.txt").is_file());
        assert!(!install_dir.join("public/old.txt").exists());
        assert_eq!(std::fs::read_to_string(install_dir.join("CHANGELOG.md"))?, "# v2");

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
