pub mod auth;
pub mod error;
pub mod me;
pub mod reports;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::Method;
use axum::routing::{MethodRouter, get, post};

use crate::AppState;

fn registered() -> Vec<(Method, &'static str, MethodRouter<AppState>)> {
    vec![
        (Method::POST, "/api/v1/auth/login", post(auth::login)),
        (Method::POST, "/api/v1/auth/logout", post(auth::logout)),
        (Method::GET, "/api/v1/me", get(me::get)),
        (
            Method::POST,
            "/api/v1/reports",
            post(reports::post).layer(DefaultBodyLimit::max(reports::MAX_COMPRESSED_BYTES)),
        ),
    ]
}

pub fn router() -> Router<AppState> {
    registered()
        .into_iter()
        .fold(Router::new(), |router, (_, path, method_router)| {
            router.route(path, method_router)
        })
}

/// Every API route, for the visibility test that walks them all.
pub fn routes() -> Vec<(Method, &'static str)> {
    registered()
        .into_iter()
        .map(|(method, path, _)| (method, path))
        .collect()
}
