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
            ticks
                .every(5.minutes(), crate::services::relay_deploy::auto_redeploy_tick)
                .name("relay-auto-redeploy")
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
            let mut hosts: Vec<String> = Vec::new();
            if let Ok(raw) = std::env::var("TRUSTED_HOSTS") {
                for entry in raw.split(',').map(str::trim).filter(|entry| !entry.is_empty()) {
                    let entry = entry.to_string();
                    if !hosts.contains(&entry) {
                        hosts.push(entry);
                    }
                }
            }
            if let Ok(app_url) = std::env::var("APP_URL")
                && let Ok(parsed) = url::Url::parse(app_url.trim())
                && let Some(host) = parsed.host_str().filter(|h| !h.is_empty())
            {
                let host = host.to_string();
                if !hosts.contains(&host) {
                    hosts.push(host);
                }
            }
            for loopback in ["127.0.0.1", "localhost"] {
                if !hosts.iter().any(|h| h == loopback) {
                    hosts.push(loopback.to_string());
                }
            }
            middleware.trust_hosts(hosts);
        })
}

pub fn create() -> Application {
    configure().create()
}
