use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use rusqlite::{Connection, OptionalExtension, Row, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::auth::{hash_blocking, verify_blocking};
use super::error::ApiError;
use crate::AppState;
use crate::auth::viewer::Viewer;
use crate::auth::{SessionViewer, cookie_value, password, session};

const MAX_NAME_CHARS: usize = 128;

#[derive(Debug, Serialize, TS)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub time_zone: String,
}

impl User {
    /// Expects the columns `id, email, name, is_admin, time_zone` first.
    pub(super) fn from_row(row: &Row) -> rusqlite::Result<User> {
        Ok(User {
            id: row.get(0)?,
            email: row.get(1)?,
            name: row.get(2)?,
            is_admin: row.get(3)?,
            time_zone: row.get(4)?,
        })
    }
}

pub(super) fn find(conn: &Connection, user_id: i64) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        "SELECT id, email, name, is_admin, time_zone FROM users WHERE id = :id",
        named_params! { ":id": user_id },
        User::from_row,
    )
    .optional()
}

pub async fn get(State(state): State<AppState>, viewer: Viewer) -> Result<Json<User>, ApiError> {
    let user_id = viewer.user_id();
    let user = state.db.read(move |conn| find(conn, user_id)).await?;
    user.map(Json).ok_or(ApiError::Unauthorized)
}

pub(super) fn valid_name(name: &str) -> Result<&str, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::BadRequest(format!(
            "name must have 1 to {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(name)
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(optional_fields)]
pub struct ProfileChanges {
    pub name: Option<String>,
    /// An IANA name such as `Europe/Berlin`.
    pub time_zone: Option<String>,
    pub password: Option<String>,
    /// Required with `password`.
    pub current_password: Option<String>,
}

/// A password change signs out every other session of the user.
pub async fn patch(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    headers: HeaderMap,
    Json(changes): Json<ProfileChanges>,
) -> Result<Json<User>, ApiError> {
    let user_id = viewer.user_id();
    let name = changes
        .name
        .as_deref()
        .map(valid_name)
        .transpose()?
        .map(str::to_owned);
    if let Some(zone) = &changes.time_zone {
        jiff::tz::TimeZone::get(zone)
            .map_err(|_| ApiError::BadRequest(format!("{zone:?} is not an IANA time zone")))?;
    }
    let new_hash = match changes.password {
        None => None,
        Some(new_password) => {
            password::check_length(&new_password).map_err(ApiError::BadRequest)?;
            let current = changes.current_password.ok_or_else(|| {
                ApiError::BadRequest("current_password is required to change the password".into())
            })?;
            let stored = state
                .db
                .read(move |conn| {
                    conn.query_row(
                        "SELECT password_hash FROM users WHERE id = :id",
                        named_params! { ":id": user_id },
                        |row| row.get::<_, Option<String>>(0),
                    )
                })
                .await?;
            let matches = match stored {
                Some(stored) => verify_blocking(current, stored).await?,
                None => false,
            };
            if !matches {
                return Err(ApiError::BadRequest("current password is wrong".into()));
            }
            Some(hash_blocking(new_password).await?)
        }
    };
    let current_cookie = cookie_value(&headers, state.config.cookie_name());
    let time_zone = changes.time_zone;
    let user = state
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE users
                 SET name = COALESCE(:name, name),
                     time_zone = COALESCE(:zone, time_zone),
                     password_hash = COALESCE(:hash, password_hash)
                 WHERE id = :id",
                named_params! { ":name": name, ":zone": time_zone, ":hash": new_hash, ":id": user_id },
            )?;
            if time_zone.is_some() {
                // The dispatcher schedules digests again in the new zone.
                conn.execute(
                    "UPDATE alert_rules SET next_send_at = NULL WHERE user_id = :id",
                    named_params! { ":id": user_id },
                )?;
            }
            if new_hash.is_some() {
                session::delete_others(conn, user_id, current_cookie.as_deref())?;
            }
            find(conn, user_id)
        })
        .await?;
    user.map(Json).ok_or(ApiError::Unauthorized)
}
