pub mod auth;
pub mod ecosystems;
pub mod environments;
pub mod error;
pub mod host_packages;
pub mod hosts;
pub mod me;
pub mod overview;
pub mod packages;
pub mod reports;
pub mod rollup;
pub mod status;
pub mod users;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::Method;
use axum::routing::{MethodRouter, delete, get, patch, post, put};

use crate::AppState;

fn registered() -> Vec<(Method, &'static str, MethodRouter<AppState>)> {
    vec![
        (Method::POST, "/api/v1/auth/login", post(auth::login)),
        (Method::POST, "/api/v1/auth/logout", post(auth::logout)),
        (Method::GET, "/api/v1/me", get(me::get)),
        (Method::GET, "/api/v1/ecosystems", get(ecosystems::get)),
        (Method::GET, "/api/v1/environments", get(environments::get)),
        (Method::GET, "/api/v1/overview", get(overview::get)),
        (Method::GET, "/api/v1/hosts", get(hosts::get_all)),
        (Method::POST, "/api/v1/hosts", post(hosts::post)),
        (Method::GET, "/api/v1/hosts/{id}", get(hosts::get_one)),
        (Method::PATCH, "/api/v1/hosts/{id}", patch(hosts::patch)),
        (Method::DELETE, "/api/v1/hosts/{id}", delete(hosts::delete)),
        (
            Method::PUT,
            "/api/v1/hosts/{id}/owners",
            put(hosts::put_owners),
        ),
        (
            Method::GET,
            "/api/v1/hosts/{id}/packages",
            get(host_packages::get),
        ),
        (Method::GET, "/api/v1/packages", get(packages::get_all)),
        (
            Method::GET,
            "/api/v1/packages/{ecosystem}/{*name}",
            get(packages::get_one),
        ),
        (Method::GET, "/api/v1/status", get(status::get)),
        (Method::GET, "/api/v1/users", get(users::get_all)),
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
