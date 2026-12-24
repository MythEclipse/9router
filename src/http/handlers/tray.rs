use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::tray;

/// `GET /api/config/tray` — tray/autostart status.
pub async fn show() -> laravel::Result<Json<Value>> {
    Ok(Json(tray::status()))
}

/// `POST /api/config/tray/install` — write the desktop autostart entry.
pub async fn install() -> laravel::Result<Json<Value>> {
    match tray::install() {
        Ok(path) => Ok(Json(json!({ "ok": true, "path": path, "status": tray::status() }))),
        Err(error) => Ok(Json(json!({ "ok": false, "error": error, "status": tray::status() }))),
    }
}

/// `POST /api/config/tray/uninstall` — remove the desktop autostart entry.
pub async fn uninstall() -> laravel::Result<Json<Value>> {
    match tray::uninstall() {
        Ok(removed) => Ok(Json(
            json!({ "ok": true, "removed": removed, "status": tray::status() }),
        )),
        Err(error) => Ok(Json(json!({ "ok": false, "error": error, "status": tray::status() }))),
    }
}
