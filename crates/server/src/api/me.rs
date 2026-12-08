use axum::Json;
use axum::extract::State;
use rusqlite::{Connection, OptionalExtension, Row, named_params};
use serde::Serialize;
use ts_rs::TS;

use super::error::ApiError;
use crate::AppState;
use crate::auth::viewer::Viewer;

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

fn find(conn: &Connection, user_id: i64) -> rusqlite::Result<Option<User>> {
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
