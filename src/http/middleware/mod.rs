mod handle_inertia_requests;
mod require_dashboard_auth;

use laravel::http::{Next, middleware};
use laravel::prelude::*;

pub use handle_inertia_requests::HandleInertiaRequests;
pub use require_dashboard_auth::require_dashboard_auth as dashboard_auth;
pub use require_dashboard_auth::require_dashboard_web_auth as dashboard_web_auth;

#[middleware]
pub async fn example_middleware(request: Request, next: Next) -> Response {
    next.run(request).await
}
