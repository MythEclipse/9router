use laravel::cookie::EncryptCookies;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::{Application, inertia, model};

use crate::http::middleware::{HandleInertiaRequests, example_middleware};
use crate::models::User;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_ticks(|ticks, _| {
            ticks
                .every(30.seconds(), crate::services::auto_backup::tick)
                .name("auto-backup")
                .when(|host| host.is_server())
                .immediately();
        })
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .api_prefix("")
                .channels(routes::channels::routes)
                .health("/up");
        })
        .with_middleware(|middleware, _| {
            middleware.replace(EncryptCookies::except(["auth_token"]));
            middleware.trust_hosts([
                "9router.asepharyana.my.id",
                "ai.asepharyana.my.id",
                "omniroute.imrnes.team",
                "127.0.0.1",
                "localhost",
            ]);
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests))
                    .append(example_middleware);
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
