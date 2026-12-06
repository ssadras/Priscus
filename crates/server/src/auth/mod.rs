pub mod password;
pub mod session;
pub mod token;
pub mod viewer;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};
use rusqlite::{Connection, OptionalExtension, named_params};

use crate::AppState;
use crate::api::error::ApiError;
use crate::config::Config;
use viewer::Viewer;

#[derive(Debug, Clone, Copy)]
pub enum Access {
    Owned,
    Public,
}

pub fn create_user(
    conn: &Connection,
    email: &str,
    name: &str,
    password_hash: &str,
    is_admin: bool,
    now: i64,
) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO users (email, name, password_hash, is_admin, created_at)
         VALUES (:email, :name, :hash, :admin, :now)",
        named_params! { ":email": email, ":name": name, ":hash": password_hash, ":admin": is_admin, ":now": now },
    )?;
    Ok(conn.last_insert_rowid())
}

/// Returns the host id and its token. The token is not stored and cannot be shown again.
pub fn create_host(
    conn: &Connection,
    name: &str,
    owner_id: i64,
    access: Access,
    now: i64,
) -> rusqlite::Result<(i64, String)> {
    let host_token = token::generate(token::HOST_PREFIX);
    let access = match access {
        Access::Owned => "owned",
        Access::Public => "public",
    };
    conn.execute(
        "INSERT INTO hosts (name, access, token_hash, created_by, created_at)
         VALUES (:name, :access, :hash, :owner, :now)",
        named_params! {
            ":name": name,
            ":access": access,
            ":hash": token::hash(&host_token),
            ":owner": owner_id,
            ":now": now,
        },
    )?;
    let host_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO host_owners (host_id, user_id) VALUES (:host, :owner)",
        named_params! { ":host": host_id, ":owner": owner_id },
    )?;
    Ok((host_id, host_token))
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// With `SameSite=Strict` this is the whole CSRF defense (architecture 10.1).
pub fn check_csrf(headers: &HeaderMap, config: &Config) -> Result<(), ApiError> {
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if !is_json {
        return Err(ApiError::BadRequest(
            "Content-Type must be application/json".into(),
        ));
    }
    match headers.get(header::ORIGIN) {
        Some(origin) if origin.as_bytes() != config.origin().as_bytes() => Err(ApiError::Forbidden),
        _ => Ok(()),
    }
}

impl FromRequestParts<AppState> for Viewer {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Viewer, ApiError> {
        let now = crate::now();
        if let Some(bearer) = bearer_token(&parts.headers) {
            if !bearer.starts_with(token::USER_PREFIX) {
                return Err(ApiError::Unauthorized);
            }
            let token_hash = token::hash(bearer);
            let user_id = state
                .db
                .write(move |conn| {
                    conn.query_row(
                        "UPDATE user_tokens SET last_used_at = :now
                         WHERE token_hash = :hash
                           AND purpose = 'api'
                           AND (expires_at IS NULL OR expires_at > :now)
                           AND user_id IN (SELECT id FROM users WHERE disabled_at IS NULL)
                         RETURNING user_id",
                        named_params! { ":hash": token_hash, ":now": now },
                        |row| row.get(0),
                    )
                    .optional()
                })
                .await?;
            return user_id.map(Viewer::new).ok_or(ApiError::Unauthorized);
        }

        let cookie = cookie_value(&parts.headers, state.config.cookie_name())
            .ok_or(ApiError::Unauthorized)?;
        let user_id = state
            .db
            .write(move |conn| session::lookup(conn, &cookie, now))
            .await?;
        let user_id = user_id.ok_or(ApiError::Unauthorized)?;
        if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) {
            check_csrf(&parts.headers, &state.config)?;
        }
        Ok(Viewer::new(user_id))
    }
}

/// The host behind a `prs_h_` token. Only the reports endpoint accepts these.
pub struct AuthenticatedHost {
    pub id: i64,
}

impl FromRequestParts<AppState> for AuthenticatedHost {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<AuthenticatedHost, ApiError> {
        let bearer = bearer_token(&parts.headers)
            .filter(|bearer| bearer.starts_with(token::HOST_PREFIX))
            .ok_or(ApiError::Unauthorized)?;
        let token_hash = token::hash(bearer);
        let host_id = state
            .db
            .read(move |conn| token::host_for_token(conn, &token_hash))
            .await?;
        host_id
            .map(|id| AuthenticatedHost { id })
            .ok_or(ApiError::Unauthorized)
    }
}
