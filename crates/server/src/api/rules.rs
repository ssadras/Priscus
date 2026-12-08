use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::hosts::{Owner, require_owner};
use super::rollup::rfc3339;
use crate::AppState;
use crate::auth::viewer::Viewer;
use crate::drift::{self, Scope as DriftScope};
use crate::ecosystem;
use crate::ingest::source_label;
use crate::rules::{Effect, Rule, Scope};

const MAX_REASON_CHARS: usize = 500;

/// A rule as the dashboard lists it.
#[derive(Debug, Serialize, TS)]
pub struct RuleDetail {
    pub id: i64,
    pub ecosystem: String,
    pub package: String,
    pub effect: Effect,
    pub scope: ScopeDetail,
    pub reason: Option<String>,
    pub author: Owner,
    pub created_at: String,
    /// Installed rows on hosts the viewer can see that this rule decides.
    pub affects: i64,
    /// The viewer is the author or owns the scoped host.
    pub can_edit: bool,
}

#[derive(Debug, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScopeDetail {
    Owned,
    Environment {
        name: String,
    },
    Host {
        id: i64,
        name: String,
    },
    Source {
        id: i64,
        host_id: i64,
        host_name: String,
        label: String,
    },
}

/// Where a new rule applies. An environment is named, because that is what the dashboard knows.
#[derive(Debug, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NewScope {
    Owned,
    Environment { name: String },
    Host { host_id: i64 },
    Source { source_id: i64 },
}

#[derive(Debug, Deserialize, TS)]
pub struct NewRule {
    pub ecosystem: String,
    pub package: String,
    pub scope: NewScope,
    pub effect: Effect,
    pub reason: Option<String>,
}

/// Only the effect and the reason can change; a rule that needs another scope is a new rule.
#[derive(Debug, Deserialize, TS)]
#[ts(optional_fields = nullable)]
pub struct RuleChanges {
    pub effect: Option<Effect>,
    /// An empty reason clears it.
    pub reason: Option<String>,
}

/// Rules the viewer may see, or just rule `id` if it is one of them. A rule on a host the viewer
/// cannot see is hidden. So is an environment or package rule of another author unless it decides
/// at least one visible row, because it would reveal that the author owns a hidden host.
fn select(
    conn: &Connection,
    viewer: &Viewer,
    id: Option<i64>,
) -> rusqlite::Result<Vec<RuleDetail>> {
    conn.prepare(&format!(
        "WITH affected AS (
             SELECT i.rule_id, COUNT(*) AS affects
             FROM installed i
             JOIN sources s ON s.id = i.source_id
             WHERE i.rule_id IS NOT NULL AND s.host_id IN {visible}
             GROUP BY i.rule_id
         )
         SELECT r.*, u.name AS author_name, e.name AS environment_name,
                h.id AS scoped_host_id, h.name AS host_name,
                src.container, src.location,
                COALESCE(a.affects, 0) AS affects,
                EXISTS (SELECT 1 FROM host_owners o
                        WHERE o.host_id = h.id AND o.user_id = :viewer) AS owns_host
         FROM rules r
         JOIN users u ON u.id = r.author_id
         LEFT JOIN affected a ON a.rule_id = r.id
         LEFT JOIN environments e ON e.id = r.environment_id
         LEFT JOIN sources src ON src.id = r.source_id
         LEFT JOIN hosts h ON h.id = COALESCE(r.host_id, src.host_id)
         WHERE (:id IS NULL OR r.id = :id)
           AND CASE r.scope
                   WHEN 'host' THEN h.id IN {visible}
                   WHEN 'source' THEN h.id IN {visible}
                   WHEN 'environment' THEN
                       EXISTS (SELECT 1 FROM hosts v
                               WHERE v.environment_id = r.environment_id AND v.id IN {visible})
                       AND (r.author_id = :viewer OR COALESCE(a.affects, 0) > 0)
                   ELSE r.author_id = :viewer OR COALESCE(a.affects, 0) > 0
               END
         ORDER BY r.created_at DESC, r.id DESC",
        visible = Viewer::VISIBLE
    ))?
    .query_map(
        named_params! { ":viewer": viewer.user_id(), ":id": id },
        |row| detail_from_row(row, viewer),
    )?
    .collect()
}

fn detail_from_row(row: &Row, viewer: &Viewer) -> rusqlite::Result<RuleDetail> {
    let rule = Rule::from_row(row)?;
    let host_name = || row.get::<_, String>("host_name");
    let scope = match rule.scope {
        Scope::Owned => ScopeDetail::Owned,
        Scope::Environment(_) => ScopeDetail::Environment {
            name: row.get("environment_name")?,
        },
        Scope::Host(id) => ScopeDetail::Host {
            id,
            name: host_name()?,
        },
        Scope::Source(id) => ScopeDetail::Source {
            id,
            host_id: row.get("scoped_host_id")?,
            host_name: host_name()?,
            label: source_label(
                &row.get::<_, String>("container")?,
                &row.get::<_, String>("location")?,
                &rule.ecosystem,
            ),
        },
    };
    Ok(RuleDetail {
        id: rule.id,
        ecosystem: rule.ecosystem,
        package: rule.package,
        effect: rule.effect,
        scope,
        reason: rule.reason,
        author: Owner {
            id: rule.author_id,
            name: row.get("author_name")?,
        },
        created_at: rfc3339(rule.created_at),
        affects: row.get("affects")?,
        can_edit: rule.author_id == viewer.user_id() || row.get("owns_host")?,
    })
}

pub async fn get_all(
    State(state): State<AppState>,
    viewer: Viewer,
) -> Result<Json<Vec<RuleDetail>>, ApiError> {
    let rules = state
        .db
        .read(move |conn| select(conn, &viewer, None))
        .await?;
    Ok(Json(rules))
}

fn valid_reason(reason: &str) -> Result<Option<String>, ApiError> {
    let reason = reason.trim();
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(ApiError::BadRequest(format!(
            "reason is longer than {MAX_REASON_CHARS} characters"
        )));
    }
    Ok((!reason.is_empty()).then(|| reason.to_owned()))
}

fn valid_effect(effect: &Effect) -> Result<(), ApiError> {
    effect.validate().map_err(ApiError::BadRequest)
}

/// The scope a new rule gets, if the viewer owns what it covers. A host or environment the viewer
/// cannot see is `NotFound`; one they can see but do not own is `Forbidden`.
fn resolve_scope(
    conn: &Connection,
    viewer: &Viewer,
    ecosystem: &str,
    scope: NewScope,
) -> rusqlite::Result<Result<Scope, ApiError>> {
    Ok(match scope {
        NewScope::Owned => {
            let owns_a_host = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM host_owners WHERE user_id = :viewer)",
                named_params! { ":viewer": viewer.user_id() },
                |row| row.get(0),
            )?;
            if owns_a_host {
                Ok(Scope::Owned)
            } else {
                Err(ApiError::Forbidden)
            }
        }
        NewScope::Host { host_id } => {
            require_owner(viewer.standing(conn, host_id)?).map(|()| Scope::Host(host_id))
        }
        NewScope::Source { source_id } => {
            let source: Option<(i64, String)> = conn
                .query_row(
                    "SELECT host_id, ecosystem FROM sources WHERE id = :source",
                    named_params! { ":source": source_id },
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match source {
                None => Err(ApiError::NotFound),
                Some((host_id, source_ecosystem)) => {
                    require_owner(viewer.standing(conn, host_id)?).and_then(|()| {
                        if source_ecosystem == ecosystem {
                            Ok(Scope::Source(source_id))
                        } else {
                            Err(ApiError::BadRequest(format!(
                                "source {source_id} holds {source_ecosystem} packages, not {ecosystem}"
                            )))
                        }
                    })
                }
            }
        }
        NewScope::Environment { name } => environment_scope(conn, viewer, &name)?,
    })
}

fn environment_scope(
    conn: &Connection,
    viewer: &Viewer,
    name: &str,
) -> rusqlite::Result<Result<Scope, ApiError>> {
    let found = conn
        .query_row(
            &format!(
                "SELECT e.id,
                        EXISTS (SELECT 1 FROM hosts h
                                JOIN host_owners o ON o.host_id = h.id AND o.user_id = :viewer
                                WHERE h.environment_id = e.id)
                 FROM environments e
                 WHERE e.name = :name
                   AND EXISTS (SELECT 1 FROM hosts h
                               WHERE h.environment_id = e.id AND h.id IN {visible})",
                visible = Viewer::VISIBLE
            ),
            named_params! { ":name": name, ":viewer": viewer.user_id() },
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()?;
    Ok(match found {
        None => Err(ApiError::NotFound),
        Some((id, true)) => Ok(Scope::Environment(id)),
        Some((_, false)) => Err(ApiError::Forbidden),
    })
}

/// Rederives the rows of one package, so the rule change shows in the same transaction.
fn recompute_package(conn: &Connection, ecosystem: &str, package: &str) -> rusqlite::Result<()> {
    let package_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM packages WHERE ecosystem = :ecosystem AND name = :package",
            named_params! { ":ecosystem": ecosystem, ":package": package },
            |row| row.get(0),
        )
        .optional()?;
    if let Some(package_id) = package_id {
        drift::recompute(conn, DriftScope::Packages(vec![package_id]), crate::now())?;
    }
    Ok(())
}

pub async fn post(
    State(state): State<AppState>,
    viewer: Viewer,
    Json(request): Json<NewRule>,
) -> Result<Json<RuleDetail>, ApiError> {
    let known = ecosystem::find(&request.ecosystem).ok_or_else(|| {
        ApiError::BadRequest(format!("unknown ecosystem {:?}", request.ecosystem))
    })?;
    let package = known.normalize(request.package.trim());
    if package.is_empty() {
        return Err(ApiError::BadRequest("package name is empty".into()));
    }
    valid_effect(&request.effect)?;
    let reason = request
        .reason
        .as_deref()
        .map(valid_reason)
        .transpose()?
        .flatten();
    let rule = state
        .db
        .write(move |conn| {
            let scope = match resolve_scope(conn, &viewer, &request.ecosystem, request.scope)? {
                Ok(scope) => scope,
                Err(error) => return Ok(Err(error)),
            };
            let (scope, effect) = (scope.columns(), request.effect.columns());
            conn.execute(
                "INSERT INTO rules (kind, ecosystem, package, scope, environment_id, host_id,
                                    source_id, classes, range, until, until_latest, reason,
                                    author_id, created_at)
                 VALUES (:kind, :ecosystem, :package, :scope, :environment, :host, :source,
                         :classes, :range, :until, :until_latest, :reason, :author, :now)",
                named_params! {
                    ":kind": effect.kind,
                    ":ecosystem": request.ecosystem,
                    ":package": package,
                    ":scope": scope.kind,
                    ":environment": scope.environment_id,
                    ":host": scope.host_id,
                    ":source": scope.source_id,
                    ":classes": effect.classes,
                    ":range": effect.range,
                    ":until": effect.until,
                    ":until_latest": effect.until_latest,
                    ":reason": reason,
                    ":author": viewer.user_id(),
                    ":now": crate::now(),
                },
            )?;
            let id = conn.last_insert_rowid();
            recompute_package(conn, &request.ecosystem, &package)?;
            Ok(Ok(select(conn, &viewer, Some(id))?
                .pop()
                .expect("the author sees the new rule")))
        })
        .await??;
    Ok(Json(rule))
}

/// The rule the viewer asks to change, or the error that says why they cannot.
fn editable(
    conn: &Connection,
    viewer: &Viewer,
    id: i64,
) -> rusqlite::Result<Result<RuleDetail, ApiError>> {
    Ok(match select(conn, viewer, Some(id))?.pop() {
        None => Err(ApiError::NotFound),
        Some(rule) if !rule.can_edit => Err(ApiError::Forbidden),
        Some(rule) => Ok(rule),
    })
}

pub async fn patch(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(id): Path<i64>,
    Json(changes): Json<RuleChanges>,
) -> Result<Json<RuleDetail>, ApiError> {
    if let Some(effect) = &changes.effect {
        valid_effect(effect)?;
    }
    let reason = changes.reason.as_deref().map(valid_reason).transpose()?;
    let rule = state
        .db
        .write(move |conn| {
            let current = match editable(conn, &viewer, id)? {
                Ok(current) => current,
                Err(error) => return Ok(Err(error)),
            };
            let effect = changes.effect.unwrap_or(current.effect).columns();
            let reason = reason.unwrap_or(current.reason);
            conn.execute(
                "UPDATE rules
                 SET kind = :kind, classes = :classes, range = :range, until = :until,
                     until_latest = :until_latest, reason = :reason
                 WHERE id = :id",
                named_params! {
                    ":kind": effect.kind,
                    ":classes": effect.classes,
                    ":range": effect.range,
                    ":until": effect.until,
                    ":until_latest": effect.until_latest,
                    ":reason": reason,
                    ":id": id,
                },
            )?;
            recompute_package(conn, &current.ecosystem, &current.package)?;
            Ok(Ok(select(conn, &viewer, Some(id))?
                .pop()
                .expect("an editor sees the rule")))
        })
        .await??;
    Ok(Json(rule))
}

pub async fn delete(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .write(move |conn| {
            let rule = match editable(conn, &viewer, id)? {
                Ok(rule) => rule,
                Err(error) => return Ok(Err(error)),
            };
            conn.execute(
                "DELETE FROM rules WHERE id = :id",
                named_params! { ":id": id },
            )?;
            recompute_package(conn, &rule.ecosystem, &rule.package)?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}
