//! Personal API tokens. Only a browser session manages them, so a leaked token cannot mint more.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rusqlite::named_params;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::rollup::rfc3339;
use crate::AppState;
use crate::auth::{SessionViewer, token};

const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Serialize, TS)]
pub struct ApiToken {
    pub id: i64,
    pub name: Option<String>,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

pub async fn get_all(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
) -> Result<Json<Vec<ApiToken>>, ApiError> {
    let user_id = viewer.user_id();
    let tokens = state
        .db
        .read(move |conn| {
            conn.prepare(
                "SELECT id, name, created_at, last_used_at
                 FROM user_tokens
                 WHERE user_id = :user AND purpose = 'api'
                 ORDER BY created_at DESC, id DESC",
            )?
            .query_map(named_params! { ":user": user_id }, |row| {
                Ok(ApiToken {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    created_at: rfc3339(row.get(2)?),
                    last_used_at: row.get::<_, Option<i64>>(3)?.map(rfc3339),
                })
            })?
            .collect()
        })
        .await?;
    Ok(Json(tokens))
}

#[derive(Debug, Deserialize, TS)]
pub struct NewApiToken {
    pub name: String,
}

#[derive(Debug, Serialize, TS)]
pub struct CreatedApiToken {
    pub id: i64,
    pub name: String,
    /// Shown once; only its hash is stored.
    pub token: String,
}

pub async fn post(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    Json(request): Json<NewApiToken>,
) -> Result<Json<CreatedApiToken>, ApiError> {
    let name = request.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::BadRequest(format!(
            "token name must have 1 to {MAX_NAME_CHARS} characters"
        )));
    }
    let user_id = viewer.user_id();
    let secret = token::generate(token::USER_PREFIX);
    let hash = token::hash(&secret);
    let stored_name = name.clone();
    let id = state
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO user_tokens (user_id, purpose, name, token_hash, created_at)
                 VALUES (:user, 'api', :name, :hash, :now)",
                named_params! { ":user": user_id, ":name": stored_name, ":hash": hash, ":now": crate::now() },
            )?;
            Ok(conn.last_insert_rowid())
        })
        .await?;
    Ok(Json(CreatedApiToken {
        id,
        name,
        token: secret,
    }))
}

pub async fn delete(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    Path(token_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let user_id = viewer.user_id();
    let deleted = state
        .db
        .write(move |conn| {
            conn.execute(
                "DELETE FROM user_tokens WHERE id = :id AND user_id = :user AND purpose = 'api'",
                named_params! { ":id": token_id, ":user": user_id },
            )
        })
        .await?;
    if deleted == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
