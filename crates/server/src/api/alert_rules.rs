//! The caller's own alert rules (N1, N2, N8). Rules are private to their owner; other users get 404.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::rollup::rfc3339;
use crate::AppState;
use crate::alerts::{self, HostMode, Layout, MinDrift, Timing};
use crate::auth::viewer::Viewer;
use crate::ecosystem;

const MAX_NAME_CHARS: usize = 80;
const MAX_LIST_ENTRIES: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostChoice {
    /// Every host the owner can see.
    Visible,
    /// Hosts the owner owns or co-owns.
    Mine,
    /// These hosts and every host in these environments, as far as the owner can see them.
    Chosen {
        hosts: Vec<i64>,
        environments: Vec<String>,
    },
}

/// Everything a user sets on an alert rule. `PATCH` replaces all of it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct AlertRuleSettings {
    pub name: String,
    pub hosts: HostChoice,
    /// Empty means every ecosystem.
    pub ecosystems: Vec<String>,
    /// `ecosystem:name`. Empty means every package.
    pub packages: Vec<String>,
    pub min_drift: MinDrift,
    pub include_stale: bool,
    pub timing: Timing,
    pub layout: Layout,
    /// RFC 3339. While it is in the future the rule records matches but sends nothing.
    pub muted_until: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct AlertRuleDetail {
    pub id: i64,
    pub settings: AlertRuleSettings,
    /// When the next digest goes out; `None` for immediate rules and until it is scheduled.
    pub next_send_at: Option<String>,
    pub created_at: String,
}

/// Settings that passed validation, in the shapes the tables store.
struct Checked {
    name: String,
    mode: HostMode,
    host_ids: Vec<i64>,
    environment_names: Vec<String>,
    ecosystems: Option<String>,
    packages: Option<String>,
    muted_until: Option<i64>,
    settings: AlertRuleSettings,
}

fn valid_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(ApiError::BadRequest(format!(
            "the name must be 1 to {MAX_NAME_CHARS} characters without line breaks"
        )));
    }
    Ok(name.to_owned())
}

fn json_list(entries: &[String]) -> Option<String> {
    (!entries.is_empty()).then(|| serde_json::to_string(entries).expect("strings serialize"))
}

fn check(settings: AlertRuleSettings) -> Result<Checked, ApiError> {
    let name = valid_name(&settings.name)?;
    let mut ecosystems = settings.ecosystems.clone();
    ecosystems.sort();
    ecosystems.dedup();
    if let Some(unknown) = ecosystems.iter().find(|id| ecosystem::find(id).is_none()) {
        return Err(ApiError::BadRequest(format!(
            "unknown ecosystem {unknown:?}"
        )));
    }
    let mut packages = Vec::new();
    for entry in &settings.packages {
        let known = entry
            .split_once(':')
            .and_then(|(id, package)| Some((ecosystem::find(id)?, package.trim())))
            .filter(|(_, package)| !package.is_empty())
            .ok_or_else(|| {
                ApiError::BadRequest(format!("{entry:?} is not of the form ecosystem:package"))
            })?;
        packages.push(format!("{}:{}", known.0.id(), known.0.normalize(known.1)));
    }
    packages.sort();
    packages.dedup();
    let (mode, host_ids, environment_names) = match &settings.hosts {
        HostChoice::Visible => (HostMode::Visible, Vec::new(), Vec::new()),
        HostChoice::Mine => (HostMode::Mine, Vec::new(), Vec::new()),
        HostChoice::Chosen {
            hosts,
            environments,
        } => {
            if hosts.is_empty() && environments.is_empty() {
                return Err(ApiError::BadRequest(
                    "choose at least one host or environment".into(),
                ));
            }
            (HostMode::Chosen, hosts.clone(), environments.clone())
        }
    };
    if [packages.len(), host_ids.len(), environment_names.len()]
        .iter()
        .any(|&count| count > MAX_LIST_ENTRIES)
    {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_LIST_ENTRIES} packages, hosts or environments"
        )));
    }
    let muted_until = settings
        .muted_until
        .as_deref()
        .map(|text| {
            text.parse::<jiff::Timestamp>()
                .map(|at| at.as_second())
                .map_err(|e| ApiError::BadRequest(format!("muted_until is not RFC 3339: {e}")))
        })
        .transpose()?;
    Ok(Checked {
        name,
        mode,
        host_ids,
        environment_names,
        ecosystems: json_list(&ecosystems),
        packages: json_list(&packages),
        muted_until,
        settings,
    })
}

/// The viewer's alert rules, or just rule `id` if it is theirs.
fn select(
    conn: &Connection,
    viewer: &Viewer,
    id: Option<i64>,
) -> rusqlite::Result<Vec<AlertRuleDetail>> {
    let mut rules = conn
        .prepare(
            "SELECT id, name, hosts, ecosystems, packages, min_drift, include_stale, timing,
                    layout, muted_until, next_send_at, created_at
             FROM alert_rules
             WHERE user_id = :viewer AND (:id IS NULL OR id = :id)
             ORDER BY id",
        )?
        .query_map(
            named_params! { ":viewer": viewer.user_id(), ":id": id },
            |row| {
                let mode: HostMode = row.get(2)?;
                let hosts = match mode {
                    HostMode::Visible => HostChoice::Visible,
                    HostMode::Mine => HostChoice::Mine,
                    // Filled in below, once the statement is free.
                    HostMode::Chosen => HostChoice::Chosen {
                        hosts: Vec::new(),
                        environments: Vec::new(),
                    },
                };
                let muted_until: Option<i64> = row.get(9)?;
                let next_send_at: Option<i64> = row.get(10)?;
                Ok(AlertRuleDetail {
                    id: row.get(0)?,
                    settings: AlertRuleSettings {
                        name: row.get(1)?,
                        hosts,
                        ecosystems: json_list_column(row, 3)?,
                        packages: json_list_column(row, 4)?,
                        min_drift: row.get(5)?,
                        include_stale: row.get(6)?,
                        timing: row.get(7)?,
                        layout: row.get(8)?,
                        muted_until: muted_until.map(rfc3339),
                    },
                    next_send_at: next_send_at.map(rfc3339),
                    created_at: rfc3339(row.get(11)?),
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for rule in &mut rules {
        if matches!(rule.settings.hosts, HostChoice::Chosen { .. }) {
            rule.settings.hosts = chosen_targets(conn, viewer, rule.id)?;
        }
    }
    Ok(rules)
}

fn json_list_column(row: &Row, column: usize) -> rusqlite::Result<Vec<String>> {
    let Some(json) = row.get::<_, Option<String>>(column)? else {
        return Ok(Vec::new());
    };
    serde_json::from_str(&json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
    })
}

/// The targets of a rule that the viewer can still see.
fn chosen_targets(
    conn: &Connection,
    viewer: &Viewer,
    rule_id: i64,
) -> rusqlite::Result<HostChoice> {
    let hosts = conn
        .prepare(&format!(
            "SELECT t.host_id
             FROM alert_rule_targets t
             WHERE t.rule_id = :rule AND t.host_id IN {visible}
             ORDER BY t.host_id",
            visible = Viewer::VISIBLE
        ))?
        .query_map(
            named_params! { ":rule": rule_id, ":viewer": viewer.user_id() },
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    let environments = conn
        .prepare(&format!(
            "SELECT e.name
             FROM alert_rule_targets t
             JOIN environments e ON e.id = t.environment_id
             WHERE t.rule_id = :rule
               AND EXISTS (SELECT 1 FROM hosts h
                           WHERE h.environment_id = e.id AND h.id IN {visible})
             ORDER BY e.name",
            visible = Viewer::VISIBLE
        ))?
        .query_map(
            named_params! { ":rule": rule_id, ":viewer": viewer.user_id() },
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(HostChoice::Chosen {
        hosts,
        environments,
    })
}

pub async fn get_all(
    State(state): State<AppState>,
    viewer: Viewer,
) -> Result<Json<Vec<AlertRuleDetail>>, ApiError> {
    Ok(Json(
        state
            .db
            .read(move |conn| select(conn, &viewer, None))
            .await?,
    ))
}

/// Writes the rule, replaces its targets and baselines it. `id` is `None` for a new rule.
/// A host or environment the viewer cannot see is refused like one that does not exist.
fn store(
    conn: &Connection,
    viewer: &Viewer,
    id: Option<i64>,
    checked: &Checked,
    stale_before: i64,
) -> rusqlite::Result<Result<i64, ApiError>> {
    let now = crate::now();
    let mut host_ids = Vec::new();
    for &host_id in &checked.host_ids {
        let visible: bool = conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM hosts h WHERE h.id = :host AND h.id IN {visible})",
                visible = Viewer::VISIBLE
            ),
            named_params! { ":host": host_id, ":viewer": viewer.user_id() },
            |row| row.get(0),
        )?;
        if !visible {
            return Ok(Err(ApiError::NotFound));
        }
        host_ids.push(host_id);
    }
    let mut environment_ids = Vec::new();
    for name in &checked.environment_names {
        let found: Option<i64> = conn
            .query_row(
                &format!(
                    "SELECT e.id
                     FROM environments e
                     WHERE e.name = :name
                       AND EXISTS (SELECT 1 FROM hosts h
                                   WHERE h.environment_id = e.id AND h.id IN {visible})",
                    visible = Viewer::VISIBLE
                ),
                named_params! { ":name": name, ":viewer": viewer.user_id() },
                |row| row.get(0),
            )
            .optional()?;
        let Some(environment_id) = found else {
            return Ok(Err(ApiError::BadRequest(format!(
                "unknown environment {name:?}"
            ))));
        };
        environment_ids.push(environment_id);
    }

    let settings = &checked.settings;
    let rule_id = match id {
        None => {
            conn.execute(
                "INSERT INTO alert_rules (user_id, name, hosts, ecosystems, packages, min_drift,
                                          include_stale, timing, layout, muted_until,
                                          created_at, updated_at)
                 VALUES (:user, :name, :hosts, :ecosystems, :packages, :min_drift,
                         :include_stale, :timing, :layout, :muted_until, :now, :now)",
                named_params! {
                    ":user": viewer.user_id(),
                    ":name": checked.name,
                    ":hosts": checked.mode,
                    ":ecosystems": checked.ecosystems,
                    ":packages": checked.packages,
                    ":min_drift": settings.min_drift,
                    ":include_stale": settings.include_stale,
                    ":timing": settings.timing,
                    ":layout": settings.layout,
                    ":muted_until": checked.muted_until,
                    ":now": now,
                },
            )?;
            conn.last_insert_rowid()
        }
        Some(id) => {
            let changed = conn.execute(
                "UPDATE alert_rules
                 SET name = :name, hosts = :hosts, ecosystems = :ecosystems, packages = :packages,
                     min_drift = :min_drift, include_stale = :include_stale, timing = :timing,
                     layout = :layout, muted_until = :muted_until, next_send_at = NULL,
                     updated_at = :now
                 WHERE id = :id AND user_id = :user",
                named_params! {
                    ":id": id,
                    ":user": viewer.user_id(),
                    ":name": checked.name,
                    ":hosts": checked.mode,
                    ":ecosystems": checked.ecosystems,
                    ":packages": checked.packages,
                    ":min_drift": settings.min_drift,
                    ":include_stale": settings.include_stale,
                    ":timing": settings.timing,
                    ":layout": settings.layout,
                    ":muted_until": checked.muted_until,
                    ":now": now,
                },
            )?;
            if changed == 0 {
                return Ok(Err(ApiError::NotFound));
            }
            conn.execute(
                "DELETE FROM alert_rule_targets WHERE rule_id = :id",
                named_params! { ":id": id },
            )?;
            id
        }
    };
    for host_id in host_ids {
        conn.execute(
            "INSERT INTO alert_rule_targets (rule_id, host_id) VALUES (:rule, :host)",
            named_params! { ":rule": rule_id, ":host": host_id },
        )?;
    }
    for environment_id in environment_ids {
        conn.execute(
            "INSERT INTO alert_rule_targets (rule_id, environment_id) VALUES (:rule, :environment)",
            named_params! { ":rule": rule_id, ":environment": environment_id },
        )?;
    }
    alerts::baseline(conn, rule_id, stale_before, now)?;
    Ok(Ok(rule_id))
}

pub async fn post(
    State(state): State<AppState>,
    viewer: Viewer,
    Json(settings): Json<AlertRuleSettings>,
) -> Result<Json<AlertRuleDetail>, ApiError> {
    let checked = check(settings)?;
    let stale_before = alerts::stale_before(&state.config, crate::now());
    let rule = state
        .db
        .write(move |conn| {
            let id = match store(conn, &viewer, None, &checked, stale_before)? {
                Ok(id) => id,
                Err(error) => return Ok(Err(error)),
            };
            Ok(Ok(select(conn, &viewer, Some(id))?
                .pop()
                .expect("the owner sees the new rule")))
        })
        .await??;
    Ok(Json(rule))
}

pub async fn patch(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(id): Path<i64>,
    Json(settings): Json<AlertRuleSettings>,
) -> Result<Json<AlertRuleDetail>, ApiError> {
    let checked = check(settings)?;
    let stale_before = alerts::stale_before(&state.config, crate::now());
    let rule = state
        .db
        .write(move |conn| {
            let id = match store(conn, &viewer, Some(id), &checked, stale_before)? {
                Ok(id) => id,
                Err(error) => return Ok(Err(error)),
            };
            Ok(Ok(select(conn, &viewer, Some(id))?
                .pop()
                .expect("the owner sees the rule")))
        })
        .await??;
    Ok(Json(rule))
}

pub async fn delete(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let removed = state
        .db
        .write(move |conn| {
            conn.execute(
                "DELETE FROM alert_rules WHERE id = :id AND user_id = :user",
                named_params! { ":id": id, ":user": viewer.user_id() },
            )
        })
        .await?;
    if removed == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
