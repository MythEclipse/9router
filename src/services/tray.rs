use serde_json::{Value, json};

pub fn autostart_path() -> String {
    if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .map(|home| format!("{home}/Library/LaunchAgents/com.9router.app.plist"))
            .unwrap_or_default()
    } else if cfg!(target_os = "windows") {
        std::env::var("APPDATA")
            .map(|dir| format!("{dir}\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\9router.lnk"))
            .unwrap_or_default()
    } else {
        std::env::var("HOME")
            .map(|home| format!("{home}/.config/autostart/9router.desktop"))
            .unwrap_or_default()
    }
}

pub fn status() -> Value {
    let path = autostart_path();
    let installed = !path.is_empty() && std::path::Path::new(&path).exists();
    json!({
        "platform": std::env::consts::OS,
        "autostartPath": path,
        "installed": installed,
        "enabled": std::env::var("TRAY_ENABLED").as_deref() == Ok("1"),
    })
}

pub fn install() -> Result<String, String> {
    let path = autostart_path();
    if !cfg!(target_os = "linux") {
        return Err(format!(
            "autostart install is not supported on {} (expected path: {path})",
            std::env::consts::OS
        ));
    }
    if path.is_empty() {
        return Err("HOME is not set; cannot resolve autostart path".into());
    }
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let exe = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "9router".into());
    let entry =
        format!("[Desktop Entry]\nType=Application\nName=9router\nExec={exe}\nX-GNOME-Autostart-enabled=true\n");
    std::fs::write(&path, entry).map_err(|error| error.to_string())?;
    Ok(path)
}

pub fn uninstall() -> Result<bool, String> {
    let path = autostart_path();
    if path.is_empty() || !std::path::Path::new(&path).exists() {
        return Ok(false);
    }
    std::fs::remove_file(&path).map_err(|error| error.to_string())?;
    Ok(true)
}
