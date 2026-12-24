use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

#[laravel::query]
pub struct DumpQuery {
    file: Option<String>,
}

const DUMP_FILES: &[&str] = &[
    "1_req_client.json",
    "2_req_source.json",
    "3_req_openai.json",
    "4_req_target.json",
    "5_res_provider.txt",
    "6_res_openai.txt",
    "7_res_client.txt",
];

pub async fn load(Query(query): Query<DumpQuery>) -> laravel::Result<Response> {
    let Some(file) = query.file else {
        return Ok(Response::new(Json(json!({ "success": false, "error": "Missing file" }))).with_status(400));
    };
    let Some(path) = dump_path(&file) else {
        return Ok(Response::new(Json(json!({ "success": false, "error": "Invalid file" }))).with_status(400));
    };
    match tokio::fs::read_to_string(path).await {
        Ok(content) => Ok(Response::new(Json(json!({ "success": true, "content": content })))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(Response::new(Json(json!({ "success": false, "error": "File not found" }))).with_status(404))
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn save(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(file) = body.get("file").and_then(Value::as_str) else {
        return Ok(Response::new(Json(json!({ "success": false, "error": "Missing file" }))).with_status(400));
    };
    let Some(path) = dump_path(file) else {
        return Ok(Response::new(Json(json!({ "success": false, "error": "Invalid file" }))).with_status(400));
    };
    let Some(content) = body.get("content").and_then(Value::as_str) else {
        return Ok(Response::new(Json(json!({ "success": false, "error": "Missing content" }))).with_status(400));
    };
    tokio::fs::create_dir_all(path.parent().expect("dump path has a parent")).await?;
    tokio::fs::write(path, content).await?;
    Ok(Response::new(Json(json!({ "success": true }))))
}

fn dump_path(file: &str) -> Option<std::path::PathBuf> {
    DUMP_FILES
        .contains(&file)
        .then(|| std::path::Path::new("logs").join("translator").join(file))
}
