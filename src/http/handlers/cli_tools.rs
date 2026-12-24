use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::cli_tools::CliTools;

#[laravel::query]
struct CliToolQuery {
    profile: Option<String>,
}

pub async fn show(Params(tool): Params<String>, request: Request) -> laravel::Result<Response> {
    let Some(tool) = settings_tool(&tool) else {
        return Ok(error_response(404, "Unknown CLI tool"));
    };
    let query = request.query::<CliToolQuery>().await?;
    if tool != "hermes" && query.profile.is_some() {
        return Ok(error_response(400, "Profile selection is only supported for Hermes"));
    }
    let host = match CliTools::for_host() {
        Ok(host) => host,
        Err(error) => return Ok(error_response(500, &error)),
    };
    match host.status_for(tool, query.profile.as_deref()).await {
        Ok(body) => Ok(Response::new(Json(body))),
        Err(error) => Ok(error_response(error_status(&error), &error)),
    }
}

pub async fn update(Params(tool): Params<String>, request: Request) -> laravel::Result<Response> {
    let Some(tool) = settings_tool(&tool) else {
        return Ok(error_response(404, "Unknown CLI tool"));
    };
    let query = request.query::<CliToolQuery>().await?;
    if tool != "hermes" && query.profile.is_some() {
        return Ok(error_response(400, "Profile selection is only supported for Hermes"));
    }
    let body: Value = match request.parse::<Value>() {
        Ok(mut body) => {
            if tool == "hermes"
                && let Some(profile) = query.profile
            {
                body["profile"] = json!(profile);
            }
            body
        }
        Err(_) => return Ok(error_response(400, "Invalid request body")),
    };
    let host = match CliTools::for_host() {
        Ok(host) => host,
        Err(error) => return Ok(error_response(500, &error)),
    };
    match host.apply(tool, &body).await {
        Ok(body) => Ok(Response::new(Json(body))),
        Err(error) => Ok(error_response(error_status(&error), &error)),
    }
}

pub async fn destroy(Params(tool): Params<String>, request: Request) -> laravel::Result<Response> {
    let Some(tool) = settings_tool(&tool) else {
        return Ok(error_response(404, "Unknown CLI tool"));
    };
    let query = request.query::<CliToolQuery>().await?;
    if tool != "hermes" && query.profile.is_some() {
        return Ok(error_response(400, "Profile selection is only supported for Hermes"));
    }
    let host = match CliTools::for_host() {
        Ok(host) => host,
        Err(error) => return Ok(error_response(500, &error)),
    };
    match host.reset_for(tool, query.profile.as_deref()).await {
        Ok(body) => Ok(Response::new(Json(body))),
        Err(error) => Ok(error_response(error_status(&error), &error)),
    }
}

pub async fn hermes_profiles() -> laravel::Result<Json<Value>> {
    let host = CliTools::for_host().map_err(std::io::Error::other)?;
    match host.hermes_profiles().await {
        Ok(profiles) => Ok(Json(profiles)),
        Err(error) => Err(std::io::Error::other(error).into()),
    }
}

pub async fn all_statuses() -> laravel::Result<Json<Value>> {
    match CliTools::for_host() {
        Ok(host) => Ok(Json(host.all_statuses().await)),
        Err(_) => Ok(Json(json!({}))),
    }
}

fn settings_tool(path: &str) -> Option<&str> {
    let tool = path.strip_suffix("-settings")?;
    CliTools::supports(tool).then_some(tool)
}

fn error_response(status: u16, error: &str) -> Response {
    Response::new(Json(json!({ "error": error }))).with_status(status)
}

fn error_status(error: &str) -> u16 {
    if error.starts_with("Unsupported CLI tool") || error.ends_with("not found") {
        404
    } else if error.contains("required")
        || error.contains("not supported")
        || error.starts_with("Invalid Hermes profile")
    {
        400
    } else {
        500
    }
}
