use laravel::config;
use laravel::config::cors::{Allowed, Cors};
use laravel::time::ToSpan;

#[config::section]
fn cors() -> Cors {
    let origins = match std::env::var("CORS_ORIGINS") {
        Ok(raw) if !raw.trim().is_empty() => {
            let list: Vec<String> = raw
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
                .collect();
            if list.is_empty() {
                Allowed::Any
            } else {
                Allowed::only(list)
            }
        }
        _ => Allowed::Any,
    };
    Cors {
        paths: vec!["api/*".to_owned()],
        methods: Allowed::Any,
        origins,
        origin_patterns: Vec::new(),
        headers: Allowed::Any,
        exposed_headers: Vec::new(),
        max_age: Some(0.seconds().into()),
        credentials: false,
    }
}
