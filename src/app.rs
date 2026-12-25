use laravel::Application;
use laravel::cookie::EncryptCookies;
use laravel::foundation::ApplicationBuilder;
use laravel::model;
use laravel::prelude::*;

use crate::models::User;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_providers(|providers| {
            providers.add(crate::admin::panel());
        })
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
            if let Ok(raw) = std::env::var("TRUSTED_PROXIES")
                && !raw.trim().is_empty()
            {
                let proxies: Vec<&str> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .collect();
                if !proxies.is_empty() {
                    middleware.trust_proxies(proxies);
                }
            } else {
                middleware.trust_proxies([
                    "127.0.0.1/8",
                    "::1/128",
                    "10.0.0.0/8",
                    "172.16.0.0/12",
                    "192.168.0.0/16",
                ]);
            }
            const DEFAULT_TRUSTED_HOSTS: [&str; 5] = [
                "9router.asepharyana.my.id",
                "ai.asepharyana.my.id",
                "omniroute.imrnes.team",
                "127.0.0.1",
                "localhost",
            ];
            if let Ok(raw) = std::env::var("TRUSTED_HOSTS")
                && !raw.trim().is_empty()
            {
                let mut hosts: Vec<&str> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .collect();
                if !hosts.is_empty() {
                    for loopback in ["127.0.0.1", "localhost"] {
                        if !hosts.contains(&loopback) {
                            hosts.push(loopback);
                        }
                    }
                    middleware.trust_hosts(hosts);
                } else {
                    middleware.trust_hosts(DEFAULT_TRUSTED_HOSTS);
                }
            } else {
                middleware.trust_hosts(DEFAULT_TRUSTED_HOSTS);
            }
        })
}

pub fn create() -> Application {
    configure().create()
}
