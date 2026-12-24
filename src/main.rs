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

fn main() -> ExitCode {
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
