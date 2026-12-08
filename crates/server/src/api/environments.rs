use axum::Json;
use axum::extract::State;
use rusqlite::named_params;

use super::error::ApiError;
use crate::AppState;
use crate::auth::viewer::Viewer;

/// Names of the environments that have at least one host the viewer can see.
pub async fn get(
    State(state): State<AppState>,
    viewer: Viewer,
) -> Result<Json<Vec<String>>, ApiError> {
    let names = state
        .db
        .read(move |conn| {
            conn.prepare(&format!(
                "SELECT e.name
                 FROM environments e
                 WHERE EXISTS (SELECT 1 FROM hosts h
                               WHERE h.environment_id = e.id AND h.id IN {visible})
                 ORDER BY e.name",
                visible = Viewer::VISIBLE
            ))?
            .query_map(named_params! { ":viewer": viewer.user_id() }, |row| {
                row.get(0)
            })?
            .collect()
        })
        .await?;
    Ok(Json(names))
}
