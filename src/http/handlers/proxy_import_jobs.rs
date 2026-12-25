use laravel::http::Request;
use laravel::prelude::*;
use laravel::task;
use serde_json::{Value, json};

use crate::services::storage::{kv, now_iso, proxy_pools};

const POLL_MS: u64 = 1_000;
const RECENT_JOBS: usize = 10;
const MAX_IMPORT_ENTRIES: usize = 500;

#[laravel::query]
pub struct ImportJobQuery {
    id: Option<String>,
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(entries) = body.get("entries").and_then(Value::as_array) else {
        return Ok(Response::new(Json(json!({ "error": "Entries must be an array" }))).with_status(400));
    };
    if entries.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "Nothing to import" }))).with_status(400));
    }
    if entries.len() > MAX_IMPORT_ENTRIES {
        return Ok(Response::new(Json(json!({
            "error": format!("Too many entries (max {MAX_IMPORT_ENTRIES})")
        })))
        .with_status(400));
    }

    let mut validated = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let name = entry.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let proxy_url = entry.get("proxyUrl").and_then(Value::as_str).unwrap_or("").trim();
        let valid_url = reqwest::Url::parse(proxy_url)
            .map(|url| matches!(url.scheme(), "http" | "https"))
            .unwrap_or(false);
        if name.is_empty() || !valid_url {
            return Ok(Response::new(Json(json!({
                "error": format!("Entry {}: missing name or invalid http(s) proxyUrl", index + 1)
            })))
            .with_status(400));
        }
        validated.push(json!({ "name": name, "proxyUrl": proxy_url }));
    }

    let id = format!("import-{}", uuid::Uuid::new_v4().simple());
    let created_at = now_iso();
    let total = validated.len();
    let job = json!({
        "id": id,
        "jobId": id,
        "status": "queued",
        "progress": 0,
        "message": "Importing proxy pools",
        "counts": { "created": 0, "skipped": 0, "failed": 0, "processed": 0, "total": total },
        "error": null,
        "cancelRequested": false,
        "createdAt": created_at,
        "updatedAt": created_at,
    });
    kv::put("proxyImportJobs", &id, &job).await?;

    let job_id = id.clone();
    if let Err(error) = task::background(async move { process_import_job(job_id, validated).await }) {
        let mut failed_job = job;
        failed_job["status"] = json!("error");
        failed_job["error"] = json!(error.to_string());
        failed_job["message"] = json!("Could not start proxy import");
        failed_job["updatedAt"] = json!(now_iso());
        kv::put("proxyImportJobs", &id, &failed_job).await?;
        return Err(error);
    }

    Ok(Response::new(Json(json!({
        "jobId": id,
        "status": "queued",
        "total": total,
        "pollMs": POLL_MS,
    })))
    .with_status(201))
}

async fn process_import_job(id: String, entries: Vec<Value>) -> laravel::Result<()> {
    let Some(mut job) = kv::get("proxyImportJobs", &id).await? else {
        return Ok(());
    };
    if job.get("status").and_then(Value::as_str) == Some("cancelled") {
        return Ok(());
    }

    job["status"] = json!("running");
    job["updatedAt"] = json!(now_iso());
    kv::put("proxyImportJobs", &id, &job).await?;
    let total = entries.len() as u64;

    for entry in entries {
        let Some(current) = kv::get("proxyImportJobs", &id).await? else {
            return Ok(());
        };
        if current.get("status").and_then(Value::as_str) == Some("cancelled") {
            return Ok(());
        }

        let result = proxy_pools::create(&entry).await;
        let Some(current) = kv::get("proxyImportJobs", &id).await? else {
            return Ok(());
        };
        if current.get("status").and_then(Value::as_str) == Some("cancelled") {
            return Ok(());
        }
        job = current;

        match result {
            Ok(_) => {
                let counts = job["counts"].as_object_mut().expect("import counts are an object");
                counts["created"] = json!(counts["created"].as_u64().unwrap_or(0) + 1);
            }
            Err(error) => {
                let counts = job["counts"].as_object_mut().expect("import counts are an object");
                counts["failed"] = json!(counts["failed"].as_u64().unwrap_or(0) + 1);
                counts["processed"] = json!(counts["processed"].as_u64().unwrap_or(0) + 1);
                job["progress"] = json!(counts["processed"].as_u64().unwrap_or(0) * 100 / total);
                job["status"] = json!("error");
                job["error"] = json!(error.to_string());
                job["message"] = json!("Proxy import failed");
                job["updatedAt"] = json!(now_iso());
                kv::put("proxyImportJobs", &id, &job).await?;
                return Ok(());
            }
        }

        let counts = job["counts"].as_object_mut().expect("import counts are an object");
        counts["processed"] = json!(counts["processed"].as_u64().unwrap_or(0) + 1);
        job["progress"] = json!(counts["processed"].as_u64().unwrap_or(0) * 100 / total);
        job["updatedAt"] = json!(now_iso());
        kv::put("proxyImportJobs", &id, &job).await?;
    }

    job["status"] = json!("done");
    job["progress"] = json!(100);
    job["message"] = json!("Proxy import complete");
    job["updatedAt"] = json!(now_iso());
    kv::put("proxyImportJobs", &id, &job).await?;
    Ok(())
}

pub async fn index(Query(query): Query<ImportJobQuery>) -> laravel::Result<Response> {
    if let Some(id) = query.id {
        return match kv::get("proxyImportJobs", &id).await? {
            Some(job) => Ok(Response::new(Json(json!({ "job": job })))),
            None => Ok(Response::new(Json(json!({ "error": "Job not found" }))).with_status(404)),
        };
    }
    let mut jobs = kv::list("proxyImportJobs").await?;
    jobs.sort_by(|left, right| {
        right
            .get("createdAt")
            .and_then(Value::as_str)
            .cmp(&left.get("createdAt").and_then(Value::as_str))
    });
    jobs.truncate(RECENT_JOBS);
    Ok(Response::new(Json(json!({ "jobs": jobs }))))
}

pub async fn destroy(Query(query): Query<ImportJobQuery>) -> laravel::Result<Response> {
    let Some(id) = query.id else {
        return Ok(Response::new(Json(json!({ "error": "Missing job id" }))).with_status(400));
    };
    let Some(mut job) = kv::get("proxyImportJobs", &id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Job not found" }))).with_status(404));
    };
    if matches!(job.get("status").and_then(Value::as_str), Some("queued" | "running")) {
        job["status"] = json!("cancelled");
        job["message"] = json!("Import cancelled");
        job["updatedAt"] = json!(now_iso());
        kv::put("proxyImportJobs", &id, &job).await?;
    }
    Ok(Response::new(Json(json!({ "ok": true }))))
}
