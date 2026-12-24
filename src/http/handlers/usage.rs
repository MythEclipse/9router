use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::usage;

pub async fn index() -> laravel::Result<Json<Value>> {
    let history = usage::recent(100).await?;
    let totals = usage::totals().await?;
    Ok(Json(json!({ "history": history, "totals": totals })))
}

pub async fn metrics() -> laravel::Result<String> {
    let totals = usage::totals().await?;
    let requests = totals.get("requests").and_then(Value::as_i64).unwrap_or(0);
    let prompt = totals.get("promptTokens").and_then(Value::as_i64).unwrap_or(0);
    let completion = totals.get("completionTokens").and_then(Value::as_i64).unwrap_or(0);
    Ok(format!(
        "# HELP nine_router_requests_total Total gateway requests\n# TYPE nine_router_requests_total counter\nnine_router_requests_total {requests}\n# TYPE nine_router_prompt_tokens_total counter\nnine_router_prompt_tokens_total {prompt}\n# TYPE nine_router_completion_tokens_total counter\nnine_router_completion_tokens_total {completion}\n"
    ))
}
