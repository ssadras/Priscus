use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, Row, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::rollup::{Counts, rfc3339};
use crate::AppState;
use crate::auth::viewer::{Standing, Viewer};
use crate::auth::{Access, SessionViewer, create_host, token};
use crate::config::Config;
use crate::drift::{self, Scope as DriftScope};
use crate::ecosystem::Drift;

const MAX_NAME_CHARS: usize = 128;

/// How the viewer relates to a host they can see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum Relation {
    /// The viewer is the only owner.
    Mine,
    CoOwned,
    /// The viewer is not an owner; the host is public.
    Public,
}

impl Relation {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Relation::Mine => "mine",
            Relation::CoOwned => "co-owned",
            Relation::Public => "public",
        }
    }
}

impl FromSql for Relation {
    fn column_result(value: ValueRef) -> FromSqlResult<Relation> {
        match value.as_str()? {
            "mine" => Ok(Relation::Mine),
            "co-owned" => Ok(Relation::CoOwned),
            "public" => Ok(Relation::Public),
            other => Err(FromSqlError::Other(
                format!("unknown relation {other:?}").into(),
            )),
        }
    }
}

/// The filters of `GET /overview`, `GET /hosts` and `GET /packages` (U4). They narrow the hosts
/// the viewer can see, never widen them.
#[derive(Debug, Default, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Filters {
    pub environment: Option<String>,
    pub access: Option<Relation>,
    pub ecosystem: Option<String>,
    pub drift: Option<Drift>,
    /// Case-insensitive substring of the host name, or of the package name on `/packages`.
    pub q: Option<String>,
}

/// A host `h`'s relation to the viewer, as the strings of `Relation`. Bind `:viewer`.
pub(super) const RELATION: &str = "CASE
                        WHEN NOT EXISTS (SELECT 1 FROM host_owners
                                         WHERE host_id = h.id AND user_id = :viewer) THEN 'public'
                        WHEN (SELECT COUNT(*) FROM host_owners WHERE host_id = h.id) = 1 THEN 'mine'
                        ELSE 'co-owned'
                    END";

#[derive(Debug, Clone, Serialize, TS)]
pub struct Owner {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct CollectorError {
    pub scope: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct Host {
    pub id: i64,
    pub name: String,
    pub hostname: Option<String>,
    /// Unset until the first report names one.
    pub environment: Option<String>,
    pub access: Access,
    pub relation: Relation,
    pub owners: Vec<Owner>,
    pub created_at: String,
    pub last_report_at: Option<String>,
    pub stale: bool,
    pub reboot_required: Option<bool>,
    pub agent_version: Option<String>,
    pub arch: Option<String>,
    pub os_name: Option<String>,
    pub os_version: Option<String>,
    pub kernel_running: Option<String>,
    pub kernel_latest: Option<String>,
    /// When the host's apt package lists were last refreshed; unset for hosts without apt.
    pub apt_lists_updated_at: Option<String>,
    pub counts: Counts,
    pub errors: Vec<CollectorError>,
}

/// Visible hosts matching `filters`, worst first, with their rollups. `host_id` narrows to one host.
/// A host counts as stale when its last report is older than `stale_before` or missing.
pub(super) fn list(
    conn: &Connection,
    viewer: &Viewer,
    host_id: Option<i64>,
    filters: &Filters,
    stale_before: i64,
) -> rusqlite::Result<Vec<Host>> {
    // Rollups are computed per host in the inner query; the outer one filters on them.
    let mut statement = conn.prepare(&format!(
        "SELECT id, name, hostname, environment, access, relation, created_at, last_report_at,
                reboot_required, agent_version, arch, os_name, os_version, kernel_running,
                kernel_latest, errors, n_current, n_patch, n_minor, n_major, n_unknown,
                apt_lists_updated_at
         FROM (
             SELECT h.id, h.name, h.hostname, e.name AS environment, h.access,
                    {relation} AS relation,
                    h.created_at, h.last_report_at, h.reboot_required, h.agent_version, h.arch,
                    h.os_name, h.os_version, h.kernel_running, h.kernel_latest, h.errors,
                    COALESCE(SUM(i.drift = 'current'), 0) AS n_current,
                    COALESCE(SUM(i.drift = 'patch' AND i.counted), 0) AS n_patch,
                    COALESCE(SUM(i.drift = 'minor' AND i.counted), 0) AS n_minor,
                    COALESCE(SUM(i.drift = 'major' AND i.counted), 0) AS n_major,
                    COALESCE(SUM(i.drift = 'unknown'), 0) AS n_unknown,
                    (SELECT json_extract(channel, '$.lists_updated_at') FROM sources
                     WHERE host_id = h.id AND kind = 'system' AND ecosystem = 'deb') AS apt_lists_updated_at
             FROM hosts h
             LEFT JOIN environments e ON e.id = h.environment_id
             LEFT JOIN sources s ON s.host_id = h.id
                                AND (:ecosystem IS NULL OR s.ecosystem = :ecosystem)
             LEFT JOIN installed i ON i.source_id = s.id
             WHERE h.id IN {visible}
               AND (:host IS NULL OR h.id = :host)
               AND (:environment IS NULL OR e.name = :environment)
               AND (:q IS NULL OR instr(lower(h.name), lower(:q)) > 0)
               AND (:ecosystem IS NULL OR s.id IS NOT NULL)
             GROUP BY h.id
         )
         WHERE (:access IS NULL OR relation = :access)
           AND (:drift IS NULL OR CASE :drift
                    WHEN 'current' THEN n_current
                    WHEN 'patch' THEN n_patch
                    WHEN 'minor' THEN n_minor
                    WHEN 'major' THEN n_major
                    ELSE n_unknown
                END > 0)
         ORDER BY n_major DESC, n_minor DESC, n_patch DESC, name",
        visible = Viewer::VISIBLE,
        relation = RELATION
    ))?;
    let mut hosts = statement
        .query_map(
            named_params! {
                ":viewer": viewer.user_id(),
                ":host": host_id,
                ":environment": filters.environment,
                ":q": filters.q,
                ":ecosystem": filters.ecosystem,
                ":access": filters.access.map(Relation::as_str),
                ":drift": filters.drift.map(Drift::as_str),
            },
            |row| host_from_row(row, stale_before),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    attach_owners(conn, viewer, &mut hosts)?;
    Ok(hosts)
}

fn host_from_row(row: &Row, stale_before: i64) -> rusqlite::Result<Host> {
    let last_report_at: Option<i64> = row.get(7)?;
    let errors: Option<String> = row.get(15)?;
    let errors = errors
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(15, rusqlite::types::Type::Text, Box::new(e))
        })?
        .unwrap_or_default();
    Ok(Host {
        id: row.get(0)?,
        name: row.get(1)?,
        hostname: row.get(2)?,
        environment: row.get(3)?,
        access: row.get(4)?,
        relation: row.get(5)?,
        owners: Vec::new(),
        created_at: rfc3339(row.get(6)?),
        last_report_at: last_report_at.map(rfc3339),
        stale: last_report_at.is_none_or(|at| at < stale_before),
        reboot_required: row.get(8)?,
        agent_version: row.get(9)?,
        arch: row.get(10)?,
        os_name: row.get(11)?,
        os_version: row.get(12)?,
        kernel_running: row.get(13)?,
        kernel_latest: row.get(14)?,
        apt_lists_updated_at: row.get(21)?,
        counts: Counts::from_row(row, 16)?,
        errors,
    })
}

fn attach_owners(conn: &Connection, viewer: &Viewer, hosts: &mut [Host]) -> rusqlite::Result<()> {
    let ids = serde_json::to_string(&hosts.iter().map(|host| host.id).collect::<Vec<_>>())
        .expect("ids serialize");
    let mut statement = conn.prepare(&format!(
        "SELECT o.host_id, u.id, u.name
         FROM host_owners o
         JOIN users u ON u.id = o.user_id
         WHERE o.host_id IN (SELECT value FROM json_each(:ids))
           AND o.host_id IN {visible}
         ORDER BY u.name",
        visible = Viewer::VISIBLE
    ))?;
    let mut owners: HashMap<i64, Vec<Owner>> = HashMap::new();
    let rows = statement.query_map(
        named_params! { ":ids": ids, ":viewer": viewer.user_id() },
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                Owner {
                    id: row.get(1)?,
                    name: row.get(2)?,
                },
            ))
        },
    )?;
    for row in rows {
        let (host_id, owner) = row?;
        owners.entry(host_id).or_default().push(owner);
    }
    for host in hosts {
        host.owners = owners.remove(&host.id).unwrap_or_default();
    }
    Ok(())
}

/// Hosts last reported before this Unix time are stale.
pub(super) fn stale_before(config: &Config) -> i64 {
    crate::now() - i64::try_from(config.hosts.stale_after.as_secs()).unwrap_or(i64::MAX)
}

pub async fn get_all(
    State(state): State<AppState>,
    viewer: Viewer,
    Query(filters): Query<Filters>,
) -> Result<Json<Vec<Host>>, ApiError> {
    let stale_before = stale_before(&state.config);
    let hosts = state
        .db
        .read(move |conn| list(conn, &viewer, None, &filters, stale_before))
        .await?;
    Ok(Json(hosts))
}

pub async fn get_one(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(host_id): Path<i64>,
) -> Result<Json<Host>, ApiError> {
    let stale_before = stale_before(&state.config);
    let hosts = state
        .db
        .read(move |conn| {
            list(
                conn,
                &viewer,
                Some(host_id),
                &Filters::default(),
                stale_before,
            )
        })
        .await?;
    hosts.into_iter().next().map(Json).ok_or(ApiError::NotFound)
}

#[derive(Debug, Deserialize, TS)]
#[ts(optional_fields)]
pub struct NewHost {
    pub name: String,
    /// Defaults to the caller alone; must include the caller.
    pub owners: Option<Vec<i64>>,
    pub access: Access,
    /// Only fills in the install command: the agent's own config names the environment.
    pub environment: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct Enrolled {
    pub host: Host,
    /// Shown once; only its hash is stored.
    pub token: String,
    pub install_command: String,
}

const DEFAULT_ENVIRONMENT: &str = "default";

fn install_command(config: &Config, token: &str, environment: &str) -> String {
    format!(
        "curl -fsSL {}/install-agent.sh | sudo sh -s -- --token {token} --environment {environment}",
        config.public_url.trim_end_matches('/')
    )
}

fn valid_name(name: &str) -> Result<&str, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::BadRequest(format!(
            "host name must have 1 to {MAX_NAME_CHARS} characters"
        )));
    }
    Ok(name)
}

/// Environment names end up in a shell command, so only plain characters are allowed.
fn valid_environment(environment: &str) -> Result<&str, ApiError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if environment.is_empty() || !environment.chars().all(plain) {
        return Err(ApiError::BadRequest(
            "environment may only contain letters, digits, '.', '_' and '-'".into(),
        ));
    }
    Ok(environment)
}

/// Sorted, deduplicated owner ids, every one an active user.
pub(super) fn valid_owners(
    conn: &Connection,
    owners: &[i64],
) -> rusqlite::Result<Result<Vec<i64>, ApiError>> {
    let mut owners = owners.to_vec();
    owners.sort_unstable();
    owners.dedup();
    if owners.is_empty() {
        return Ok(Err(ApiError::BadRequest(
            "a host needs at least one owner".into(),
        )));
    }
    let json = serde_json::to_string(&owners).expect("ids serialize");
    let known: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users
         WHERE disabled_at IS NULL AND id IN (SELECT value FROM json_each(:ids))",
        named_params! { ":ids": json },
        |row| row.get(0),
    )?;
    if usize::try_from(known).ok() != Some(owners.len()) {
        return Ok(Err(ApiError::BadRequest("unknown owner".into())));
    }
    Ok(Ok(owners))
}

fn name_taken(conn: &Connection, name: &str, except_host: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM hosts WHERE name = :name AND id <> :host)",
        named_params! { ":name": name, ":host": except_host },
        |row| row.get(0),
    )
}

pub(super) fn replace_owners(
    conn: &Connection,
    host_id: i64,
    owners: &[i64],
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM host_owners WHERE host_id = :host",
        named_params! { ":host": host_id },
    )?;
    let mut insert =
        conn.prepare("INSERT INTO host_owners (host_id, user_id) VALUES (:host, :user)")?;
    for owner in owners {
        insert.execute(named_params! { ":host": host_id, ":user": owner })?;
    }
    Ok(())
}

pub async fn post(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    Json(request): Json<NewHost>,
) -> Result<Json<Enrolled>, ApiError> {
    let name = valid_name(&request.name)?.to_owned();
    let environment = valid_environment(
        request
            .environment
            .as_deref()
            .unwrap_or(DEFAULT_ENVIRONMENT),
    )?
    .to_owned();
    let caller = viewer.user_id();
    let owners = request.owners.unwrap_or_else(|| vec![caller]);
    if !owners.contains(&caller) {
        return Err(ApiError::BadRequest("owners must include you".into()));
    }
    let access = request.access;
    let stale_before = stale_before(&state.config);
    let enrolled = state
        .db
        .write(move |conn| {
            let owners = match valid_owners(conn, &owners)? {
                Ok(owners) => owners,
                Err(error) => return Ok(Err(error)),
            };
            if name_taken(conn, &name, 0)? {
                return Ok(Err(ApiError::Conflict(
                    "a host with this name already exists".into(),
                )));
            }
            let (host_id, token) = create_host(conn, &name, caller, access, crate::now())?;
            replace_owners(conn, host_id, &owners)?;
            let host = list(
                conn,
                &viewer,
                Some(host_id),
                &Filters::default(),
                stale_before,
            )?
            .pop()
            .expect("the creator owns the new host");
            Ok(Ok((host, token)))
        })
        .await??;
    let (host, token) = enrolled;
    let install_command = install_command(&state.config, &token, &environment);
    Ok(Json(Enrolled {
        host,
        token,
        install_command,
    }))
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(optional_fields)]
pub struct HostChanges {
    pub name: Option<String>,
    pub access: Option<Access>,
}

pub(super) fn require_owner(standing: Standing) -> Result<(), ApiError> {
    match standing {
        Standing::Owner => Ok(()),
        Standing::Visible => Err(ApiError::Forbidden),
        Standing::Hidden => Err(ApiError::NotFound),
    }
}

pub async fn patch(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(host_id): Path<i64>,
    Json(changes): Json<HostChanges>,
) -> Result<Json<Host>, ApiError> {
    let name = changes
        .name
        .as_deref()
        .map(valid_name)
        .transpose()?
        .map(str::to_owned);
    let access = changes.access.map(Access::as_str);
    let stale_before = stale_before(&state.config);
    let host = state
        .db
        .write(move |conn| {
            if let Err(error) = require_owner(viewer.standing(conn, host_id)?) {
                return Ok(Err(error));
            }
            if let Some(name) = &name
                && name_taken(conn, name, host_id)?
            {
                return Ok(Err(ApiError::Conflict(
                    "a host with this name already exists".into(),
                )));
            }
            conn.execute(
                "UPDATE hosts SET name = COALESCE(:name, name), access = COALESCE(:access, access)
                 WHERE id = :host",
                named_params! { ":name": name, ":access": access, ":host": host_id },
            )?;
            let host = list(
                conn,
                &viewer,
                Some(host_id),
                &Filters::default(),
                stale_before,
            )?
            .pop()
            .expect("an owner sees the host");
            Ok(Ok(host))
        })
        .await??;
    Ok(Json(host))
}

pub async fn delete(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(host_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .write(move |conn| {
            if let Err(error) = require_owner(viewer.standing(conn, host_id)?) {
                return Ok(Err(error));
            }
            conn.execute(
                "DELETE FROM hosts WHERE id = :host",
                named_params! { ":host": host_id },
            )?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, TS)]
pub struct NewOwners {
    pub owners: Vec<i64>,
}

pub async fn put_owners(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    Path(host_id): Path<i64>,
    Json(request): Json<NewOwners>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .write(move |conn| {
            if let Err(error) = require_owner(viewer.standing(conn, host_id)?) {
                return Ok(Err(error));
            }
            let owners = match valid_owners(conn, &request.owners)? {
                Ok(owners) => owners,
                Err(error) => return Ok(Err(error)),
            };
            replace_owners(conn, host_id, &owners)?;
            // Rules apply only while their author owns the host.
            drift::recompute(conn, DriftScope::Host(host_id), crate::now())?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize, TS)]
pub struct RotatedToken {
    /// Shown once; only its hash is stored.
    pub token: String,
    pub install_command: String,
}

/// The old token stops working at once; the host keeps its data until the new one reports.
pub async fn rotate_token(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    Path(host_id): Path<i64>,
) -> Result<Json<RotatedToken>, ApiError> {
    let token = token::generate(token::HOST_PREFIX);
    let hash = token::hash(&token);
    let environment = state
        .db
        .write(move |conn| {
            if let Err(error) = require_owner(viewer.standing(conn, host_id)?) {
                return Ok(Err(error));
            }
            conn.query_row(
                "UPDATE hosts SET token_hash = :hash
                 WHERE id = :host
                 RETURNING (SELECT name FROM environments WHERE id = environment_id)",
                named_params! { ":hash": hash, ":host": host_id },
                |row| row.get::<_, Option<String>>(0),
            )
            .map(Ok)
        })
        .await??;
    let environment = environment.as_deref().unwrap_or(DEFAULT_ENVIRONMENT);
    Ok(Json(RotatedToken {
        install_command: install_command(&state.config, &token, environment),
        token,
    }))
}

pub async fn revoke_token(
    State(state): State<AppState>,
    SessionViewer(viewer): SessionViewer,
    Path(host_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .write(move |conn| {
            if let Err(error) = require_owner(viewer.standing(conn, host_id)?) {
                return Ok(Err(error));
            }
            conn.execute(
                "UPDATE hosts SET token_hash = NULL WHERE id = :host",
                named_params! { ":host": host_id },
            )?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}
