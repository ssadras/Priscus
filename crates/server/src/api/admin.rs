//! User administration and orphan-host reassignment, for administrators using a browser session.
//!
//! Admins get no view of host data (architecture 9.1). The only host names they see are those of
//! hosts nobody owns, or that a deletion would leave without owner: they must be able to name them
//! to resolve them, and a name reveals nothing else about the host.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use rusqlite::{Connection, named_params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use super::hosts::{NewOwners, replace_owners, valid_owners};
use super::me::valid_name;
use super::rollup::rfc3339;
use crate::AppState;
use crate::auth::link::{self, Purpose};
use crate::auth::{AdminSession, session};

const MAX_EMAIL_CHARS: usize = 254;

#[derive(Debug, Serialize, TS)]
pub struct AdminUser {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub disabled: bool,
    /// The user has not yet set a password from their invite.
    pub invite_pending: bool,
    pub created_at: String,
}

/// All users, or only `user_id`, by name.
fn users(conn: &Connection, user_id: Option<i64>) -> rusqlite::Result<Vec<AdminUser>> {
    conn.prepare(
        "SELECT id, email, name, is_admin, disabled_at IS NOT NULL, password_hash IS NULL, created_at
         FROM users
         WHERE :id IS NULL OR id = :id
         ORDER BY name, id",
    )?
    .query_map(named_params! { ":id": user_id }, |row| {
        Ok(AdminUser {
            id: row.get(0)?,
            email: row.get(1)?,
            name: row.get(2)?,
            is_admin: row.get(3)?,
            disabled: row.get(4)?,
            invite_pending: row.get(5)?,
            created_at: rfc3339(row.get(6)?),
        })
    })?
    .collect()
}

pub async fn get_all(
    State(state): State<AppState>,
    _admin: AdminSession,
) -> Result<Json<Vec<AdminUser>>, ApiError> {
    Ok(Json(state.db.read(|conn| users(conn, None)).await?))
}

#[derive(Debug, Deserialize, TS)]
pub struct NewUser {
    pub email: String,
    pub name: String,
    pub is_admin: bool,
}

#[derive(Debug, Serialize, TS)]
pub struct Invitation {
    pub user: AdminUser,
    /// Shown once; email delivery comes with the mail work package.
    pub link: String,
}

fn valid_email(email: &str) -> Result<&str, ApiError> {
    let email = email.trim();
    let well_formed = email.chars().count() <= MAX_EMAIL_CHARS
        && !email.contains(char::is_whitespace)
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    if !well_formed {
        return Err(ApiError::BadRequest("enter a valid email address".into()));
    }
    Ok(email)
}

pub async fn post(
    State(state): State<AppState>,
    _admin: AdminSession,
    Json(request): Json<NewUser>,
) -> Result<Json<Invitation>, ApiError> {
    let email = valid_email(&request.email)?.to_owned();
    let name = valid_name(&request.name)?.to_owned();
    let is_admin = request.is_admin;
    let now = crate::now();
    let (user, invite_token) = state
        .db
        .write(move |conn| {
            let taken: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM users WHERE email = :email)",
                named_params! { ":email": email },
                |row| row.get(0),
            )?;
            if taken {
                return Ok(Err(ApiError::Conflict(
                    "a user with this email already exists".into(),
                )));
            }
            conn.execute(
                "INSERT INTO users (email, name, is_admin, created_at)
                 VALUES (:email, :name, :admin, :now)",
                named_params! { ":email": email, ":name": name, ":admin": is_admin, ":now": now },
            )?;
            let user_id = conn.last_insert_rowid();
            crate::alerts::create_starter_rule(conn, user_id, now)?;
            let invite_token = link::issue(conn, user_id, Purpose::Invite, now)?;
            let user = users(conn, Some(user_id))?
                .pop()
                .expect("the user was just created");
            Ok(Ok((user, invite_token)))
        })
        .await??;
    Ok(Json(Invitation {
        user,
        link: link::url(&state.config, Purpose::Invite, &invite_token),
    }))
}

#[derive(Debug, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(optional_fields)]
pub struct UserChanges {
    pub name: Option<String>,
    pub is_admin: Option<bool>,
    /// Disabling also signs the user out everywhere.
    pub disabled: Option<bool>,
}

pub async fn patch(
    State(state): State<AppState>,
    admin: AdminSession,
    Path(user_id): Path<i64>,
    Json(changes): Json<UserChanges>,
) -> Result<Json<AdminUser>, ApiError> {
    let name = changes
        .name
        .as_deref()
        .map(valid_name)
        .transpose()?
        .map(str::to_owned);
    if user_id == admin.user_id
        && (changes.disabled == Some(true) || changes.is_admin == Some(false))
    {
        return Err(ApiError::BadRequest(
            "you cannot disable or demote yourself".into(),
        ));
    }
    let now = crate::now();
    let user = state
        .db
        .write(move |conn| {
            let updated = conn.execute(
                "UPDATE users
                 SET name = COALESCE(:name, name),
                     is_admin = COALESCE(:admin, is_admin),
                     disabled_at = CASE :disabled
                         WHEN 1 THEN COALESCE(disabled_at, :now)
                         WHEN 0 THEN NULL
                         ELSE disabled_at
                     END
                 WHERE id = :id",
                named_params! {
                    ":name": name,
                    ":admin": changes.is_admin,
                    ":disabled": changes.disabled,
                    ":now": now,
                    ":id": user_id,
                },
            )?;
            if updated == 0 {
                return Ok(None);
            }
            if changes.disabled == Some(true) {
                session::delete_others(conn, user_id, None)?;
            }
            Ok(users(conn, Some(user_id))?.pop())
        })
        .await?;
    user.map(Json).ok_or(ApiError::NotFound)
}

#[derive(Debug, Serialize, TS)]
pub struct ResetLink {
    /// Shown once; it works for one hour.
    pub link: String,
}

pub async fn post_reset(
    State(state): State<AppState>,
    _admin: AdminSession,
    Path(user_id): Path<i64>,
) -> Result<Json<ResetLink>, ApiError> {
    let reset_token = state
        .db
        .write(move |conn| {
            let exists: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM users WHERE id = :id)",
                named_params! { ":id": user_id },
                |row| row.get(0),
            )?;
            if !exists {
                return Ok(None);
            }
            link::issue(conn, user_id, Purpose::Reset, crate::now()).map(Some)
        })
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(ResetLink {
        link: link::url(&state.config, Purpose::Reset, &reset_token),
    }))
}

#[derive(Debug, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Removal {
    /// Takes over the hosts the removed user solely owns.
    pub successor: Option<i64>,
}

pub async fn delete(
    State(state): State<AppState>,
    admin: AdminSession,
    Path(user_id): Path<i64>,
    Query(removal): Query<Removal>,
) -> Result<StatusCode, ApiError> {
    if user_id == admin.user_id {
        return Err(ApiError::BadRequest("you cannot delete yourself".into()));
    }
    state
        .db
        .write(move |conn| {
            let sole_owned = sole_owned_hosts(conn, user_id)?;
            if !sole_owned.is_empty() {
                let Some(successor) = removal.successor else {
                    let names: Vec<_> = sole_owned.iter().map(|(_, name)| name.as_str()).collect();
                    return Ok(Err(ApiError::Conflict(format!(
                        "the user is the only owner of {}; choose a successor",
                        names.join(", ")
                    ))));
                };
                let active: bool = conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM users WHERE id = :id AND disabled_at IS NULL)",
                    named_params! { ":id": successor },
                    |row| row.get(0),
                )?;
                if successor == user_id || !active {
                    return Ok(Err(ApiError::BadRequest("unknown successor".into())));
                }
                for (host_id, _) in &sole_owned {
                    conn.execute(
                        "INSERT INTO host_owners (host_id, user_id) VALUES (:host, :user)",
                        named_params! { ":host": host_id, ":user": successor },
                    )?;
                }
            }
            let deleted = conn.execute(
                "DELETE FROM users WHERE id = :id",
                named_params! { ":id": user_id },
            )?;
            Ok(if deleted == 0 {
                Err(ApiError::NotFound)
            } else {
                Ok(())
            })
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}

/// Id and name of every host the user owns alone.
fn sole_owned_hosts(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<(i64, String)>> {
    conn.prepare(
        "SELECT h.id, h.name
         FROM hosts h
         JOIN host_owners o ON o.host_id = h.id
         WHERE o.user_id = :user
           AND (SELECT COUNT(*) FROM host_owners WHERE host_id = h.id) = 1
         ORDER BY h.name",
    )?
    .query_map(named_params! { ":user": user_id }, |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?
    .collect()
}

#[derive(Debug, Serialize, TS)]
pub struct OrphanHost {
    pub id: i64,
    pub name: String,
}

pub async fn get_orphan_hosts(
    State(state): State<AppState>,
    _admin: AdminSession,
) -> Result<Json<Vec<OrphanHost>>, ApiError> {
    let hosts = state
        .db
        .read(|conn| {
            conn.prepare(
                "SELECT id, name FROM hosts
                 WHERE NOT EXISTS (SELECT 1 FROM host_owners WHERE host_id = hosts.id)
                 ORDER BY name",
            )?
            .query_map([], |row| {
                Ok(OrphanHost {
                    id: row.get(0)?,
                    name: row.get(1)?,
                })
            })?
            .collect()
        })
        .await?;
    Ok(Json(hosts))
}

/// A host that has owners answers 404 like a missing one, so admins cannot probe for hosts.
pub async fn put_orphan_owners(
    State(state): State<AppState>,
    _admin: AdminSession,
    Path(host_id): Path<i64>,
    Json(request): Json<NewOwners>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .write(move |conn| {
            let is_orphan: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM hosts
                                WHERE id = :host
                                  AND NOT EXISTS (SELECT 1 FROM host_owners WHERE host_id = :host))",
                named_params! { ":host": host_id },
                |row| row.get(0),
            )?;
            if !is_orphan {
                return Ok(Err(ApiError::NotFound));
            }
            let owners = match valid_owners(conn, &request.owners)? {
                Ok(owners) => owners,
                Err(error) => return Ok(Err(error)),
            };
            replace_owners(conn, host_id, &owners)?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT)
}
