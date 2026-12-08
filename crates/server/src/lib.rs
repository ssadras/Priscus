pub mod alerts;
pub mod api;
pub mod assets;
pub mod auth;
pub mod client_ip;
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
pub mod security_headers;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::middleware::from_fn_with_state;
use axum::routing::get;

use api::auth::LoginThrottle;
use api::error::ApiError;
use api::reports::ReportThrottle;
use config::Config;
use db::Db;

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub config: Arc<Config>,
    pub login_throttle: Arc<LoginThrottle>,
    pub report_throttle: Arc<ReportThrottle>,
    /// Wakes the resolver when a report brings packages it has no upstream data for.
    pub resolver_wake: Arc<tokio::sync::Notify>,
}

impl AppState {
    pub fn new(db: Arc<Db>, config: Config) -> AppState {
        AppState {
            db,
            config: Arc::new(config),
            login_throttle: Arc::default(),
            report_throttle: Arc::default(),
            resolver_wake: Arc::default(),
        }
    }
}

pub fn app(state: AppState) -> Router {
    health_routes()
        .with_state(state.clone())
        .merge(downloads::router().with_state(state.clone()))
        .merge(api::router().with_state(state.clone()))
        .fallback(assets::serve)
        .layer(from_fn_with_state(state, security_headers::apply))
}

/// Only `/healthz`, for the optional `health_listen` address.
pub fn health_app(state: AppState) -> Router {
    health_routes()
        .with_state(state.clone())
        .layer(from_fn_with_state(state, security_headers::apply))
}

fn health_routes() -> Router<AppState> {
    Router::new().route("/healthz", get(healthz))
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
