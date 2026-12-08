use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::types::Type;
use rusqlite::{Connection, Row, named_params};
use serde::Serialize;
use ts_rs::TS;

use super::error::ApiError;
use super::hosts::{self, Filters, Host, stale_before};
use super::packages::UpstreamStatus;
use super::rollup::{Counts, rfc3339};
use crate::AppState;
use crate::auth::viewer::Viewer;
use crate::ecosystem::Drift;
use crate::rules::{Effect, EffectColumns};

#[derive(Debug, Serialize, TS)]
pub struct HostPackages {
    pub host: Host,
    pub sources: Vec<HostSource>,
}

#[derive(Debug, Serialize, TS)]
pub struct HostSource {
    pub id: i64,
    pub kind: String,
    pub ecosystem: String,
    pub container: Option<String>,
    pub app: Option<String>,
    pub location: String,
    pub error: Option<String>,
    pub counts: Counts,
    pub packages: Vec<InstalledPackage>,
}

#[derive(Debug, Serialize, TS)]
pub struct InstalledPackage {
    pub installed_id: i64,
    pub name: String,
    pub version: String,
    pub latest: Option<String>,
    pub latest_in_major: Option<String>,
    pub drift: Drift,
    pub releases_behind: Option<i64>,
    pub behind_since: Option<String>,
    pub direct: Option<bool>,
    pub rule: Option<AppliedRule>,
    pub counted: bool,
    pub upstream: Option<UpstreamState>,
}

/// The rule that won for one installed row.
#[derive(Debug, Serialize, TS)]
pub struct AppliedRule {
    pub id: i64,
    pub effect: Effect,
    pub reason: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct UpstreamState {
    pub status: UpstreamStatus,
    pub checked_at: String,
}

fn applied_rule(row: &Row) -> rusqlite::Result<Option<AppliedRule>> {
    let Some(id) = row.get(11)? else {
        return Ok(None);
    };
    let effect = Effect::from_columns(EffectColumns {
        kind: row.get(12)?,
        classes: row.get(13)?,
        range: row.get(14)?,
        until: row.get(15)?,
        until_latest: row.get(16)?,
    })
    .map_err(|error| rusqlite::Error::FromSqlConversionFailure(12, Type::Text, error.into()))?;
    Ok(Some(AppliedRule {
        id,
        effect,
        reason: row.get(17)?,
    }))
}

fn load(conn: &Connection, viewer: &Viewer, host: Host) -> rusqlite::Result<HostPackages> {
    let mut sources = conn
        .prepare(&format!(
            "SELECT s.id, s.kind, s.ecosystem, NULLIF(s.container, ''), s.app, s.location, s.error
             FROM sources s
             WHERE s.host_id = :host AND s.host_id IN {visible}
             ORDER BY s.container, s.ecosystem, s.location",
            visible = Viewer::VISIBLE
        ))?
        .query_map(
            named_params! { ":host": host.id, ":viewer": viewer.user_id() },
            |row| {
                Ok(HostSource {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    ecosystem: row.get(2)?,
                    container: row.get(3)?,
                    app: row.get(4)?,
                    location: row.get(5)?,
                    error: row.get(6)?,
                    counts: Counts::default(),
                    packages: Vec::new(),
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut statement = conn.prepare(&format!(
        "SELECT i.source_id, i.id, p.name, i.version, i.latest, i.latest_in_major, i.drift,
                i.releases_behind, i.behind_since, i.direct, i.counted,
                r.id, r.kind, r.classes, r.range, r.until, r.until_latest, r.reason,
                u.status, u.checked_at
         FROM installed i
         JOIN sources s ON s.id = i.source_id
         JOIN packages p ON p.id = i.package_id
         LEFT JOIN rules r ON r.id = i.rule_id
         LEFT JOIN upstream u ON u.package_id = p.id
         WHERE s.host_id = :host AND s.host_id IN {visible}
         ORDER BY p.name, i.version",
        visible = Viewer::VISIBLE
    ))?;
    let mut by_source: HashMap<i64, Vec<InstalledPackage>> = HashMap::new();
    let rows = statement.query_map(
        named_params! { ":host": host.id, ":viewer": viewer.user_id() },
        |row| {
            let upstream_status: Option<UpstreamStatus> = row.get(18)?;
            let behind_since: Option<i64> = row.get(8)?;
            let package = InstalledPackage {
                installed_id: row.get(1)?,
                name: row.get(2)?,
                version: row.get(3)?,
                latest: row.get(4)?,
                latest_in_major: row.get(5)?,
                drift: row.get(6)?,
                releases_behind: row.get(7)?,
                behind_since: behind_since.map(rfc3339),
                direct: row.get(9)?,
                counted: row.get(10)?,
                rule: applied_rule(row)?,
                upstream: match upstream_status {
                    Some(status) => Some(UpstreamState {
                        status,
                        checked_at: rfc3339(row.get(19)?),
                    }),
                    None => None,
                },
            };
            Ok((row.get::<_, i64>(0)?, package))
        },
    )?;
    for row in rows {
        let (source_id, package) = row?;
        by_source.entry(source_id).or_default().push(package);
    }

    for source in &mut sources {
        source.packages = by_source.remove(&source.id).unwrap_or_default();
        for package in &source.packages {
            source.counts.add_row(package.drift, package.counted);
        }
    }
    Ok(HostPackages { host, sources })
}

pub async fn get(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(host_id): Path<i64>,
) -> Result<Json<HostPackages>, ApiError> {
    let stale_before = stale_before(&state.config);
    let found = state
        .db
        .read(move |conn| {
            let host = hosts::list(
                conn,
                &viewer,
                Some(host_id),
                &Filters::default(),
                stale_before,
            )?
            .pop();
            host.map(|host| load(conn, &viewer, host)).transpose()
        })
        .await?;
    found.map(Json).ok_or(ApiError::NotFound)
}
