#![recursion_limit = "256"]

pub mod admin;
mod app;
pub mod auth;
pub mod config;
mod console;
pub mod events;
pub mod http;
pub mod launcher;
pub mod listeners;
pub mod models;
pub mod policies;
pub mod routes;
#[path = "../database/seeders/mod.rs"]
pub mod seeders;
pub mod services;
pub mod testing;

pub use app::{configure, create};
