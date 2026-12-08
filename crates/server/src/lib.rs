pub mod alerts;
pub mod api;
pub mod assets;
pub mod auth;
pub mod config;
pub mod db;
pub mod downloads;
pub mod drift;
pub mod ecosystem;
pub mod housekeeping;
pub mod ingest;
pub mod mail;
pub mod resolve;
pub mod rules;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::routing::get;

use api::auth::LoginThrottle;
use api::error::ApiError;
use config::Config;
use db::Db;

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub config: Arc<Config>,
    pub login_throttle: Arc<LoginThrottle>,
    /// Wakes the resolver when a report brings packages it has no upstream data for.
    pub resolver_wake: Arc<tokio::sync::Notify>,
}

impl AppState {
    pub fn new(db: Arc<Db>, config: Config) -> AppState {
        AppState {
            db,
            config: Arc::new(config),
            login_throttle: Arc::default(),
            resolver_wake: Arc::default(),
        }
    }
}

pub fn app(state: AppState) -> Router {
    health_app(state.clone())
        .merge(downloads::router().with_state(state.clone()))
        .merge(api::router().with_state(state))
        .fallback(assets::serve)
}

/// Only `/healthz`, for the optional `health_listen` address.
pub fn health_app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state(state)
}

async fn healthz(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<&'static str, ApiError> {
    state
        .db
        .read(|conn| conn.query_row("SELECT 1", [], |row| row.get::<_, i64>(0)))
        .await?;
    Ok("ok")
}

/// Unix seconds, the only time representation inside the server.
pub fn now() -> i64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after 1970");
    i64::try_from(since_epoch.as_secs()).expect("unix seconds fit in i64")
}
