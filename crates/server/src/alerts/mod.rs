//! Alert rules (N1-N8): matching new drift and stale hosts, baselines, scheduling and delivery.
//!
//! Every host a rule reads goes through the rule owner's `Viewer`, so a rule never sees, matches
//! or mentions a host its owner cannot see (N5).

mod dispatch;
mod matching;
mod render;
mod schedule;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, Row, named_params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use dispatch::{dispatch, run, stale_before};
pub use matching::{baseline, match_changed, match_stale};
pub use schedule::next_digest;

/// Enums stored in TEXT columns under their serde names, so the database and the API agree.
fn text_column<T: DeserializeOwned>(value: ValueRef) -> FromSqlResult<T> {
    let text = value.as_str()?;
    serde_json::from_value(text.into()).map_err(|error| FromSqlError::Other(Box::new(error)))
}

fn text_value<T: Serialize>(value: &T) -> rusqlite::Result<ToSqlOutput<'static>> {
    let json = serde_json::to_value(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    match json {
        serde_json::Value::String(text) => Ok(ToSqlOutput::from(text)),
        other => unreachable!("alert enums serialize as strings, got {other}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum MinDrift {
    Patch,
    Minor,
    Major,
}

impl MinDrift {
    /// The drift classes a rule with this minimum matches.
    fn classes(self) -> &'static str {
        match self {
            MinDrift::Patch => r#"["patch","minor","major"]"#,
            MinDrift::Minor => r#"["minor","major"]"#,
            MinDrift::Major => r#"["major"]"#,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum Timing {
    Immediate,
    Daily,
    Weekly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Host,
    Package,
}

/// Which hosts a rule watches; `Chosen` hosts and environments live in `alert_rule_targets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum HostMode {
    Visible,
    Mine,
    Chosen,
}

macro_rules! text_enum_sql {
    ($($name:ident),*) => {$(
        impl FromSql for $name {
            fn column_result(value: ValueRef) -> FromSqlResult<$name> {
                text_column(value)
            }
        }
        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                text_value(self)
            }
        }
    )*};
}
// A function cannot implement two traits for four types.
text_enum_sql!(MinDrift, Timing, Layout, HostMode);

/// An alert rule with its owner, as matching and delivery need them.
pub(crate) struct AlertRule {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub owner_email: String,
    pub owner_time_zone: String,
    pub hosts: HostMode,
    /// JSON array text, passed to SQL as it is. `None` means every ecosystem.
    pub ecosystems: Option<String>,
    /// JSON array of `ecosystem:name`. `None` means every package.
    pub packages: Option<String>,
    pub min_drift: MinDrift,
    pub include_stale: bool,
    pub timing: Timing,
    pub layout: Layout,
    pub muted_until: Option<i64>,
    pub next_send_at: Option<i64>,
}

impl AlertRule {
    fn from_row(row: &Row) -> rusqlite::Result<AlertRule> {
        Ok(AlertRule {
            id: row.get("id")?,
            user_id: row.get("user_id")?,
            name: row.get("name")?,
            owner_email: row.get("owner_email")?,
            owner_time_zone: row.get("owner_time_zone")?,
            hosts: row.get("hosts")?,
            ecosystems: row.get("ecosystems")?,
            packages: row.get("packages")?,
            min_drift: row.get("min_drift")?,
            include_stale: row.get("include_stale")?,
            timing: row.get("timing")?,
            layout: row.get("layout")?,
            muted_until: row.get("muted_until")?,
            next_send_at: row.get("next_send_at")?,
        })
    }

    pub fn is_muted(&self, now: i64) -> bool {
        self.muted_until.is_some_and(|until| now < until)
    }

    /// The rules of users who can still sign in.
    pub fn load_all(conn: &Connection) -> rusqlite::Result<Vec<AlertRule>> {
        conn.prepare(
            "SELECT r.*, u.email AS owner_email, u.time_zone AS owner_time_zone
             FROM alert_rules r
             JOIN users u ON u.id = r.user_id
             WHERE u.disabled_at IS NULL
             ORDER BY r.id",
        )?
        .query_map([], AlertRule::from_row)?
        .collect()
    }

    pub fn load(conn: &Connection, id: i64) -> rusqlite::Result<AlertRule> {
        conn.query_row(
            "SELECT r.*, u.email AS owner_email, u.time_zone AS owner_time_zone
             FROM alert_rules r
             JOIN users u ON u.id = r.user_id
             WHERE r.id = :id",
            named_params! { ":id": id },
            AlertRule::from_row,
        )
    }
}

/// Every new user gets "Weekly summary" (architecture 2). The first digest time is set by the
/// dispatcher, which knows the digest schedule.
pub fn create_starter_rule(conn: &Connection, user_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO alert_rules (user_id, name, hosts, min_drift, include_stale, timing, layout,
                                  created_at, updated_at)
         VALUES (:user, 'Weekly summary', 'mine', 'major', 1, 'weekly', 'host', :now, :now)",
        named_params! { ":user": user_id, ":now": now },
    )?;
    Ok(())
}
