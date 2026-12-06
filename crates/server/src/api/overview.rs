use axum::Json;
use axum::extract::{Query, State};
use rusqlite::{Connection, named_params};
use serde::Serialize;
use ts_rs::TS;

use super::error::ApiError;
use super::hosts::{self, Filters, Host, stale_before};
use super::rollup::{Counts, rfc3339};
use crate::AppState;
use crate::auth::viewer::Viewer;

const WORST_HOSTS: usize = 10;
const RECENT_CHANGES: i64 = 20;

#[derive(Debug, Serialize, TS)]
pub struct Overview {
    pub host_count: usize,
    pub totals: Counts,
    pub worst_hosts: Vec<Host>,
    pub stale_hosts: Vec<Host>,
    pub recent_changes: Vec<Change>,
}

#[derive(Debug, Serialize, TS)]
pub struct Change {
    pub at: String,
    pub host_id: i64,
    pub host_name: String,
    pub source: String,
    pub ecosystem: String,
    pub package: Option<String>,
    /// `added`, `removed`, `upgraded`, `downgraded`, `source_added` or `source_removed`.
    pub kind: String,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
}

fn recent_changes(
    conn: &Connection,
    viewer: &Viewer,
    hosts: &[Host],
    ecosystem: Option<&str>,
) -> rusqlite::Result<Vec<Change>> {
    let host_ids = serde_json::to_string(&hosts.iter().map(|host| host.id).collect::<Vec<_>>())
        .expect("ids serialize");
    conn.prepare(&format!(
        "SELECT c.at, h.id, h.name, c.source_label, c.ecosystem, p.name, c.kind,
                c.from_version, c.to_version
         FROM changes c
         JOIN hosts h ON h.id = c.host_id
         LEFT JOIN packages p ON p.id = c.package_id
         WHERE h.id IN {visible}
           AND h.id IN (SELECT value FROM json_each(:hosts))
           AND (:ecosystem IS NULL OR c.ecosystem = :ecosystem)
         ORDER BY c.at DESC, c.id DESC
         LIMIT :limit",
        visible = Viewer::VISIBLE
    ))?
    .query_map(
        named_params! {
            ":viewer": viewer.user_id(),
            ":hosts": host_ids,
            ":ecosystem": ecosystem,
            ":limit": RECENT_CHANGES,
        },
        |row| {
            Ok(Change {
                at: rfc3339(row.get(0)?),
                host_id: row.get(1)?,
                host_name: row.get(2)?,
                source: row.get(3)?,
                ecosystem: row.get(4)?,
                package: row.get(5)?,
                kind: row.get(6)?,
                from_version: row.get(7)?,
                to_version: row.get(8)?,
            })
        },
    )?
    .collect()
}

pub async fn get(
    State(state): State<AppState>,
    viewer: Viewer,
    Query(filters): Query<Filters>,
) -> Result<Json<Overview>, ApiError> {
    let stale_before = stale_before(&state.config);
    let overview = state
        .db
        .read(move |conn| {
            let hosts = hosts::list(conn, &viewer, None, &filters, stale_before)?;
            let recent_changes =
                recent_changes(conn, &viewer, &hosts, filters.ecosystem.as_deref())?;
            let mut totals = Counts::default();
            for host in &hosts {
                totals.add(&host.counts);
            }
            let host_count = hosts.len();
            // Hosts arrive worst first, so the first ones with counted drift are the worst.
            let worst_hosts = hosts
                .iter()
                .take_while(|host| host.counts.major + host.counts.minor + host.counts.patch > 0)
                .take(WORST_HOSTS)
                .cloned()
                .collect();
            Ok(Overview {
                host_count,
                totals,
                worst_hosts,
                stale_hosts: hosts.into_iter().filter(|host| host.stale).collect(),
                recent_changes,
            })
        })
        .await?;
    Ok(Json(overview))
}
