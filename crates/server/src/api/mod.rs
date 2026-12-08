pub mod admin;
pub mod alert_rules;
pub mod auth;
pub mod ecosystems;
pub mod environments;
pub mod error;
pub mod host_packages;
pub mod hosts;
pub mod links;
pub mod me;
pub mod overview;
pub mod packages;
pub mod reports;
pub mod rollup;
pub mod rules;
pub mod status;
pub mod tokens;
pub mod users;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::Method;
use axum::middleware::{Next, from_fn};
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, patch, post, put};

use crate::AppState;
use error::ApiError;

/// Every JSON body except a report. The largest legitimate ones are a few rule fields.
const MAX_JSON_BODY_BYTES: usize = 64 << 10;
/// Filters, a search text and a paging cursor fit comfortably.
const MAX_QUERY_BYTES: usize = 2048;

async fn limit_query(request: Request, next: Next) -> Result<Response, ApiError> {
    let query_bytes = request.uri().query().map_or(0, str::len);
    if query_bytes > MAX_QUERY_BYTES {
        return Err(ApiError::BadRequest(format!(
            "the query string is {query_bytes} bytes, the limit is {MAX_QUERY_BYTES}"
        )));
    }
    Ok(next.run(request).await)
}

fn registered() -> Vec<(Method, &'static str, MethodRouter<AppState>)> {
    vec![
        (Method::POST, "/api/v1/auth/login", post(auth::login)),
        (Method::POST, "/api/v1/auth/logout", post(auth::logout)),
        (
            Method::GET,
            "/api/v1/auth/invite/{token}",
            get(links::get_invite),
        ),
        (
            Method::POST,
            "/api/v1/auth/invite/accept",
            post(links::accept_invite),
        ),
        (
            Method::POST,
            "/api/v1/auth/reset/confirm",
            post(links::confirm_reset),
        ),
        (Method::GET, "/api/v1/me", get(me::get)),
        (Method::PATCH, "/api/v1/me", patch(me::patch)),
        (Method::GET, "/api/v1/me/tokens", get(tokens::get_all)),
        (Method::POST, "/api/v1/me/tokens", post(tokens::post)),
        (
            Method::DELETE,
            "/api/v1/me/tokens/{id}",
            delete(tokens::delete),
        ),
        (Method::GET, "/api/v1/ecosystems", get(ecosystems::get)),
        (Method::GET, "/api/v1/environments", get(environments::get)),
        (Method::GET, "/api/v1/overview", get(overview::get)),
        (Method::GET, "/api/v1/rules", get(rules::get_all)),
        (Method::POST, "/api/v1/rules", post(rules::post)),
        (Method::PATCH, "/api/v1/rules/{id}", patch(rules::patch)),
        (Method::DELETE, "/api/v1/rules/{id}", delete(rules::delete)),
        (
            Method::GET,
            "/api/v1/alert-rules",
            get(alert_rules::get_all),
        ),
        (Method::POST, "/api/v1/alert-rules", post(alert_rules::post)),
        (
            Method::PATCH,
            "/api/v1/alert-rules/{id}",
            patch(alert_rules::patch),
        ),
        (
            Method::DELETE,
            "/api/v1/alert-rules/{id}",
            delete(alert_rules::delete),
        ),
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
            Method::POST,
            "/api/v1/hosts/{id}/token",
            post(hosts::rotate_token),
        ),
        (
            Method::DELETE,
            "/api/v1/hosts/{id}/token",
            delete(hosts::revoke_token),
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
        (Method::GET, "/api/v1/admin/users", get(admin::get_all)),
        (Method::POST, "/api/v1/admin/users", post(admin::post)),
        (
            Method::PATCH,
            "/api/v1/admin/users/{id}",
            patch(admin::patch),
        ),
        (
            Method::POST,
            "/api/v1/admin/users/{id}/reset",
            post(admin::post_reset),
        ),
        (
            Method::DELETE,
            "/api/v1/admin/users/{id}",
            delete(admin::delete),
        ),
        (
            Method::GET,
            "/api/v1/admin/orphan-hosts",
            get(admin::get_orphan_hosts),
        ),
        (
            Method::PUT,
            "/api/v1/admin/hosts/{id}/owners",
            put(admin::put_orphan_owners),
        ),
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
        // The reports route sets its own, larger limit.
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES))
        .layer(from_fn(limit_query))
}

/// Every API route, for the visibility test that walks them all.
pub fn routes() -> Vec<(Method, &'static str)> {
    registered()
        .into_iter()
        .map(|(method, path, _)| (method, path))
        .collect()
}
