use axum::Json;
use axum::extract::{Path, Query, State};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::hosts::{Filters, RELATION, Relation};
use super::rollup::{Counts, rfc3339};
use crate::AppState;
use crate::auth::viewer::Viewer;
use crate::ecosystem::upstream::Release;
use crate::ecosystem::{self, Drift};
use crate::ingest::source_label;

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamStatus {
    Ok,
    NotFound,
    Error,
}

impl FromSql for UpstreamStatus {
    fn column_result(value: ValueRef) -> FromSqlResult<UpstreamStatus> {
        match value.as_str()? {
            "ok" => Ok(UpstreamStatus::Ok),
            "not_found" => Ok(UpstreamStatus::NotFound),
            "error" => Ok(UpstreamStatus::Error),
            other => Err(FromSqlError::Other(
                format!("unknown upstream status {other:?}").into(),
            )),
        }
    }
}

#[derive(Debug, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Paging {
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct PackageSummary {
    pub ecosystem: String,
    pub name: String,
    pub hosts: i64,
    pub sources: i64,
    pub counts: Counts,
    pub worst_drift: Drift,
}

#[derive(Debug, Serialize, TS)]
pub struct PackagePage {
    pub packages: Vec<PackageSummary>,
    pub next_cursor: Option<String>,
}

/// The cursor is the last `(ecosystem, name)` of a page. Ecosystem ids contain no `:`.
fn encode_cursor(summary: &PackageSummary) -> String {
    URL_SAFE_NO_PAD.encode(format!("{}:{}", summary.ecosystem, summary.name))
}

fn decode_cursor(cursor: &str) -> Result<(String, String), ApiError> {
    let invalid = || ApiError::BadRequest("invalid cursor".into());
    let bytes = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| invalid())?;
    let text = String::from_utf8(bytes).map_err(|_| invalid())?;
    let (ecosystem, name) = text.split_once(':').ok_or_else(invalid)?;
    Ok((ecosystem.to_owned(), name.to_owned()))
}

fn search(
    conn: &Connection,
    viewer: &Viewer,
    filters: &Filters,
    after: Option<(String, String)>,
    limit: usize,
) -> rusqlite::Result<Vec<PackageSummary>> {
    let (after_ecosystem, after_name) = after.unzip();
    conn.prepare(&format!(
        "SELECT p.ecosystem, p.name, COUNT(DISTINCT s.host_id), COUNT(DISTINCT s.id),
                SUM(i.drift = 'current'),
                SUM(i.drift = 'patch' AND i.counted),
                SUM(i.drift = 'minor' AND i.counted),
                SUM(i.drift = 'major' AND i.counted),
                SUM(i.drift = 'unknown')
         FROM packages p
         JOIN installed i ON i.package_id = p.id
         JOIN sources s ON s.id = i.source_id
         JOIN hosts h ON h.id = s.host_id
         LEFT JOIN environments e ON e.id = h.environment_id
         WHERE h.id IN {visible}
           AND (:q IS NULL OR instr(lower(p.name), lower(:q)) > 0)
           AND (:ecosystem IS NULL OR p.ecosystem = :ecosystem)
           AND (:environment IS NULL OR e.name = :environment)
           AND (:access IS NULL OR {relation} = :access)
           AND (:after_ecosystem IS NULL OR (p.ecosystem, p.name) > (:after_ecosystem, :after_name))
         GROUP BY p.id
         HAVING :drift IS NULL OR CASE :drift
                    WHEN 'current' THEN SUM(i.drift = 'current')
                    WHEN 'patch' THEN SUM(i.drift = 'patch' AND i.counted)
                    WHEN 'minor' THEN SUM(i.drift = 'minor' AND i.counted)
                    WHEN 'major' THEN SUM(i.drift = 'major' AND i.counted)
                    ELSE SUM(i.drift = 'unknown')
                END > 0
         ORDER BY p.ecosystem, p.name
         LIMIT :limit",
        visible = Viewer::VISIBLE,
        relation = RELATION
    ))?
    .query_map(
        named_params! {
            ":viewer": viewer.user_id(),
            ":q": filters.q,
            ":ecosystem": filters.ecosystem,
            ":environment": filters.environment,
            ":access": filters.access.map(Relation::as_str),
            ":after_ecosystem": after_ecosystem,
            ":after_name": after_name,
            ":drift": filters.drift.map(Drift::as_str),
            ":limit": i64::try_from(limit).expect("limit is at most MAX_LIMIT + 1"),
        },
        |row| {
            let counts = Counts::from_row(row, 4)?;
            Ok(PackageSummary {
                ecosystem: row.get(0)?,
                name: row.get(1)?,
                hosts: row.get(2)?,
                sources: row.get(3)?,
                worst_drift: counts.worst(),
                counts,
            })
        },
    )?
    .collect()
}

pub async fn get_all(
    State(state): State<AppState>,
    viewer: Viewer,
    Query(filters): Query<Filters>,
    Query(paging): Query<Paging>,
) -> Result<Json<PackagePage>, ApiError> {
    let limit = paging.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let after = paging.cursor.as_deref().map(decode_cursor).transpose()?;
    let mut packages = state
        .db
        .read(move |conn| search(conn, &viewer, &filters, after, limit + 1))
        .await?;
    let next_cursor = (packages.len() > limit).then(|| {
        packages.truncate(limit);
        encode_cursor(packages.last().expect("a full page is not empty"))
    });
    Ok(Json(PackagePage {
        packages,
        next_cursor,
    }))
}

#[derive(Debug, Serialize, TS)]
pub struct PackageDetail {
    pub ecosystem: String,
    pub name: String,
    pub upstream: Option<UpstreamDetail>,
    pub rows: Vec<PackageRow>,
}

#[derive(Debug, Serialize, TS)]
pub struct UpstreamDetail {
    pub status: UpstreamStatus,
    pub error: Option<String>,
    /// The registry's own pointer, else the highest stable release.
    pub latest: Option<String>,
    pub latest_tag: Option<String>,
    pub latest_released_at: Option<String>,
    pub checked_at: String,
    pub ok_at: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct PackageRow {
    pub host_id: i64,
    pub host_name: String,
    pub environment: Option<String>,
    /// The viewer owns the host, so they may set rules on it.
    pub viewer_owns: bool,
    pub source_id: i64,
    pub source: String,
    pub version: String,
    pub latest: Option<String>,
    pub latest_in_major: Option<String>,
    pub drift: Drift,
    pub releases_behind: Option<i64>,
    pub behind_since: Option<String>,
    pub counted: bool,
}

fn rows(
    conn: &Connection,
    viewer: &Viewer,
    ecosystem: &str,
    name: &str,
) -> rusqlite::Result<Vec<PackageRow>> {
    conn.prepare(&format!(
        "SELECT h.id, h.name, s.container, s.location, i.version, i.latest, i.latest_in_major,
                i.drift, i.releases_behind, i.behind_since, i.counted, s.id, e.name,
                EXISTS (SELECT 1 FROM host_owners o WHERE o.host_id = h.id AND o.user_id = :viewer)
         FROM installed i
         JOIN packages p ON p.id = i.package_id
         JOIN sources s ON s.id = i.source_id
         JOIN hosts h ON h.id = s.host_id
         LEFT JOIN environments e ON e.id = h.environment_id
         WHERE p.ecosystem = :ecosystem AND p.name = :name AND h.id IN {visible}
         ORDER BY h.name, s.container, s.location, i.version",
        visible = Viewer::VISIBLE
    ))?
    .query_map(
        named_params! { ":ecosystem": ecosystem, ":name": name, ":viewer": viewer.user_id() },
        |row| {
            let behind_since: Option<i64> = row.get(9)?;
            Ok(PackageRow {
                host_id: row.get(0)?,
                host_name: row.get(1)?,
                environment: row.get(12)?,
                viewer_owns: row.get(13)?,
                source_id: row.get(11)?,
                source: source_label(
                    &row.get::<_, String>(2)?,
                    &row.get::<_, String>(3)?,
                    ecosystem,
                ),
                version: row.get(4)?,
                latest: row.get(5)?,
                latest_in_major: row.get(6)?,
                drift: row.get(7)?,
                releases_behind: row.get(8)?,
                behind_since: behind_since.map(rfc3339),
                counted: row.get(10)?,
            })
        },
    )?
    .collect()
}

fn upstream(
    conn: &Connection,
    ecosystem: &str,
    name: &str,
) -> rusqlite::Result<Option<UpstreamDetail>> {
    let stored = conn
        .query_row(
            "SELECT u.status, u.error, u.releases, u.latest_tag, u.checked_at, u.ok_at
             FROM upstream u
             JOIN packages p ON p.id = u.package_id
             WHERE p.ecosystem = :ecosystem AND p.name = :name",
            named_params! { ":ecosystem": ecosystem, ":name": name },
            |row| {
                Ok((
                    row.get::<_, UpstreamStatus>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((status, error, releases, latest_tag, checked_at, ok_at)) = stored else {
        return Ok(None);
    };
    let releases: Vec<Release> = releases
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
        })?
        .unwrap_or_default();
    // Releases are stored ascending by the ecosystem's order, so the last stable one is the highest.
    let highest_stable = releases
        .iter()
        .rev()
        .find(|release| !release.prerelease && !release.yanked);
    let latest = latest_tag
        .clone()
        .or_else(|| highest_stable.map(|release| release.version.clone()));
    let latest_released_at = latest
        .as_ref()
        .and_then(|latest| releases.iter().find(|release| &release.version == latest))
        .and_then(|release| release.released_at);
    Ok(Some(UpstreamDetail {
        status,
        error,
        latest,
        latest_tag,
        latest_released_at: latest_released_at.map(rfc3339),
        checked_at: rfc3339(checked_at),
        ok_at: ok_at.map(rfc3339),
    }))
}

pub async fn get_one(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((ecosystem, name)): Path<(String, String)>,
) -> Result<Json<PackageDetail>, ApiError> {
    let known = ecosystem::find(&ecosystem).ok_or(ApiError::NotFound)?;
    let name = known.normalize(&name);
    let detail = state
        .db
        .read(move |conn| {
            let rows = rows(conn, &viewer, &ecosystem, &name)?;
            // A package that only hidden hosts hold looks like a missing one.
            if rows.is_empty() {
                return Ok(None);
            }
            let upstream = upstream(conn, &ecosystem, &name)?;
            Ok(Some(PackageDetail {
                ecosystem,
                name,
                upstream,
                rows,
            }))
        })
        .await?;
    detail.map(Json).ok_or(ApiError::NotFound)
}
