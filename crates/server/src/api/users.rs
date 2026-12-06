use axum::Json;
use axum::extract::{Query, State};
use rusqlite::named_params;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use crate::AppState;
use crate::auth::viewer::Viewer;

const MAX_RESULTS: i64 = 50;

#[derive(Debug, Deserialize, TS)]
#[ts(optional_fields)]
pub struct UserSearch {
    /// Case-insensitive substring of the name or email.
    pub q: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct UserSummary {
    pub id: i64,
    pub name: String,
    pub email: String,
}

/// Lets an owner pick co-owners. Any signed-in user may look others up.
pub async fn get_all(
    State(state): State<AppState>,
    _viewer: Viewer,
    Query(search): Query<UserSearch>,
) -> Result<Json<Vec<UserSummary>>, ApiError> {
    let users = state
        .db
        .read(move |conn| {
            conn.prepare(
                "SELECT id, name, email
                 FROM users
                 WHERE disabled_at IS NULL
                   AND (:q IS NULL OR instr(lower(name), lower(:q)) > 0
                                   OR instr(lower(email), lower(:q)) > 0)
                 ORDER BY name, id
                 LIMIT :limit",
            )?
            .query_map(
                named_params! { ":q": search.q, ":limit": MAX_RESULTS },
                |row| {
                    Ok(UserSummary {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        email: row.get(2)?,
                    })
                },
            )?
            .collect()
        })
        .await?;
    Ok(Json(users))
}
