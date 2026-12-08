//! Setting a password from an invite or a reset link. Neither needs a session: the link is the credential.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rusqlite::{OptionalExtension, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::auth::{hash_blocking, signed_in};
use super::error::ApiError;
use super::me;
use crate::AppState;
use crate::auth::link::{self, Purpose};
use crate::auth::{self, password, session};

#[derive(Debug, Serialize, TS)]
pub struct InviteDetails {
    pub email: String,
    pub name: String,
}

pub async fn get_invite(
    State(state): State<AppState>,
    Path(link_token): Path<String>,
) -> Result<Json<InviteDetails>, ApiError> {
    let now = crate::now();
    let details = state
        .db
        .read(move |conn| {
            let Some(user_id) = link::peek(conn, &link_token, Purpose::Invite, now)? else {
                return Ok(None);
            };
            conn.query_row(
                "SELECT email, name FROM users WHERE id = :id",
                named_params! { ":id": user_id },
                |row| {
                    Ok(InviteDetails {
                        email: row.get(0)?,
                        name: row.get(1)?,
                    })
                },
            )
            .optional()
        })
        .await?;
    details.map(Json).ok_or(ApiError::NotFound)
}

#[derive(Debug, Deserialize, TS)]
pub struct NewPassword {
    pub token: String,
    pub password: String,
}

pub async fn accept_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NewPassword>,
) -> Result<Response, ApiError> {
    set_password(state, &headers, request, Purpose::Invite).await
}

pub async fn confirm_reset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NewPassword>,
) -> Result<Response, ApiError> {
    set_password(state, &headers, request, Purpose::Reset).await
}

/// Uses the link up, sets the password, signs out every other session and signs the user in.
async fn set_password(
    state: AppState,
    headers: &HeaderMap,
    request: NewPassword,
    purpose: Purpose,
) -> Result<Response, ApiError> {
    auth::check_csrf(headers, &state.config)?;
    password::check_length(&request.password).map_err(ApiError::BadRequest)?;
    let hash = hash_blocking(request.password).await?;
    let now = crate::now();
    let signed_in_user = state
        .db
        .write(move |conn| {
            let Some(user_id) = link::consume(conn, &request.token, purpose, now)? else {
                return Ok(None);
            };
            conn.execute(
                "UPDATE users SET password_hash = :hash WHERE id = :id",
                named_params! { ":hash": hash, ":id": user_id },
            )?;
            session::delete_others(conn, user_id, None)?;
            let cookie = session::create(conn, user_id, now)?;
            let user = me::find(conn, user_id)?.expect("the link's user exists");
            Ok(Some((user, cookie)))
        })
        .await?;
    let (user, cookie) = signed_in_user.ok_or(ApiError::NotFound)?;
    Ok(signed_in(&state, user, &cookie))
}
