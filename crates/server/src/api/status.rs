use axum::Json;
use axum::extract::State;
use rusqlite::{OptionalExtension, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::rollup::rfc3339;
use crate::AppState;
use crate::auth::viewer::Viewer;

#[derive(Debug, Serialize, TS)]
pub struct Status {
    /// `None` until the resolver has finished its first run.
    pub resolver: Option<ResolverRun>,
    /// Packages on visible hosts whose last registry lookup failed.
    pub upstream_errors: i64,
    /// Emails waiting to be sent or retried.
    pub outbox_queued: i64,
    /// Emails that failed for 24 hours and will not be tried again.
    pub outbox_given_up: i64,
}

#[derive(Debug, Serialize, TS)]
pub struct ResolverRun {
    pub started_at: String,
    pub finished_at: String,
    pub checked: i64,
    pub errors: i64,
}

/// The resolver's `server_state` value, with Unix times.
#[derive(Deserialize)]
struct StoredRun {
    started_at: i64,
    finished_at: i64,
    checked: i64,
    errors: i64,
}

pub async fn get(State(state): State<AppState>, viewer: Viewer) -> Result<Json<Status>, ApiError> {
    let (stored, upstream_errors, outbox_queued, outbox_given_up) = state
        .db
        .read(move |conn| {
            let stored: Option<String> = conn
                .query_row(
                    "SELECT value FROM server_state WHERE key = 'resolver'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let upstream_errors = conn.query_row(
                &format!(
                    "SELECT COUNT(DISTINCT u.package_id)
                     FROM upstream u
                     JOIN installed i ON i.package_id = u.package_id
                     JOIN sources s ON s.id = i.source_id
                     WHERE u.status = 'error' AND s.host_id IN {visible}",
                    visible = Viewer::VISIBLE
                ),
                named_params! { ":viewer": viewer.user_id() },
                |row| row.get(0),
            )?;
            // Mail is the user's own alerts, so the counts reveal nothing about hosts.
            let (outbox_queued, outbox_given_up) = conn.query_row(
                "SELECT COALESCE(SUM(created_at + :give_up > :now), 0),
                        COALESCE(SUM(created_at + :give_up <= :now), 0)
                 FROM outbox
                 WHERE sent_at IS NULL",
                named_params! { ":give_up": crate::mail::GIVE_UP_AFTER_SECS, ":now": crate::now() },
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok((stored, upstream_errors, outbox_queued, outbox_given_up))
        })
        .await?;
    let resolver = stored
        .map(|json| serde_json::from_str::<StoredRun>(&json))
        .transpose()
        .map_err(|e| anyhow::Error::new(e).context("parsing server_state resolver"))?
        .map(|run| ResolverRun {
            started_at: rfc3339(run.started_at),
            finished_at: rfc3339(run.finished_at),
            checked: run.checked,
            errors: run.errors,
        });
    Ok(Json(Status {
        resolver,
        upstream_errors,
        outbox_queued,
        outbox_given_up,
    }))
}
