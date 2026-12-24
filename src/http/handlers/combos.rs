use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::combos;

pub async fn index() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "combos": combos::list().await? })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let created = combos::create(&body).await?;
    Ok(Response::new(Json(created)).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match combos::get(&id).await? {
        Some(combo) => Ok(Response::new(Json(combo))),
        None => Ok(Response::new(Json(json!({ "error": "Combo not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    match combos::update(&id, &body).await? {
        Some(combo) => Ok(Response::new(Json(combo))),
        None => Ok(Response::new(Json(json!({ "error": "Combo not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>) -> laravel::Result<Response> {
    if combos::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Combo not found" }))).with_status(404))
    }
}

pub async fn duplicate(Params(id): Params<String>) -> laravel::Result<Response> {
    let Some(combo) = combos::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Combo not found" }))).with_status(404));
    };
    let mut copy = combo.clone();
    if let Some(map) = copy.as_object_mut() {
        map.remove("id");
        let name = map.get("name").and_then(Value::as_str).unwrap_or("combo");
        map.insert("name".into(), json!(format!("{name} copy")));
    }
    let created = combos::create(&copy).await?;
    Ok(Response::new(Json(created)).with_status(201))
}

pub async fn presets() -> Json<Value> {
    Json(json!({ "presets": [] }))
}
