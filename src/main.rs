use std::process::ExitCode;

// mimalloc handles a server's many small, short-lived allocations across threads faster than the system allocator...
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn default_env(key: &str, value: &str) {
    if std::env::var_os(key).is_none() {
        // Safe here: called once at startup before any other thread is spawned.
        unsafe { std::env::set_var(key, value) };
    }
}

fn default_standalone_data_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return std::path::PathBuf::from(appdata).join("9router");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        if home != std::path::Path::new("/root") {
            return home.join(".9router");
        }
    }
    std::path::PathBuf::from("/var/lib/9router")
}

/// When launched from an installed standalone bundle outside the source tree,
/// point `APP_BASE_PATH` at the executable's directory and default persistent
/// data to the user's `~/.9router` (or `%APPDATA%\9router`) directory.
fn configure_standalone_paths() {
    if std::env::var_os("APP_BASE_PATH").is_some() || std::path::Path::new("public").is_dir() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let canonical = std::fs::canonicalize(&exe).unwrap_or(exe);
    let Some(exe_dir) = canonical.parent() else {
        return;
    };
    if !exe_dir.join("public").is_dir() {
        return;
    }
    unsafe { std::env::set_var("APP_BASE_PATH", exe_dir) };

    if std::env::var_os("DATA_DIR").is_none() && std::env::var_os("DATABASE_URL").is_none() {
        let data_dir = default_standalone_data_dir();
        let _ = std::fs::create_dir_all(&data_dir);
        let db_path = data_dir.join("9router.sqlite").to_string_lossy().replace('\\', "/");
        let db_url = format!("sqlite://{db_path}?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000");
        unsafe {
            std::env::set_var("DATA_DIR", &data_dir);
            std::env::set_var("DATABASE_URL", db_url);
        }
    }
}

fn main() -> ExitCode {
    configure_standalone_paths();
    // 9router historically listens on 20128; honour SERVER_PORT, then PORT.
    if std::env::var_os("SERVER_PORT").is_none()
        && let Ok(port) = std::env::var("PORT")
        && !port.trim().is_empty()
    {
        unsafe { std::env::set_var("SERVER_PORT", port) };
    }
    default_env("SERVER_PORT", "20128");
    default_env("SERVER_HOST", "0.0.0.0");
    default_env("APP_NAME", "9router");
    if let Some(code) = app::launcher::run() {
        return code;
    }
    app::configure().run()
}
