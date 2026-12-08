//! Which gaps a rule matches, recorded once per gap in `alert_items` (N4).

use rusqlite::{Connection, named_params};

use super::AlertRule;
use crate::auth::viewer::Viewer;
use crate::ecosystem::Drift;

/// A drift gap or a stale episode that a rule matches, with what an email says about it.
pub(super) struct Gap {
    /// `d:<source>:<package>:<version>:<class>` or `s:<host>:<last_report_at>`.
    pub key: String,
    pub host_id: i64,
    pub host_name: String,
    pub installed_id: Option<i64>,
    pub kind: GapKind,
}

pub(super) enum GapKind {
    Drift {
        source_label: String,
        ecosystem: String,
        package: String,
        installed: String,
        latest: Option<String>,
        class: Drift,
    },
    Stale {
        last_report_at: i64,
    },
}

/// Counted rows among `changed` (installed row ids) that the rule matches, as its owner sees
/// them. `None` means every counted row.
fn drift_gaps(
    conn: &Connection,
    rule: &AlertRule,
    changed: Option<&str>,
) -> rusqlite::Result<Vec<Gap>> {
    conn.prepare_cached(&format!(
        "SELECT 'd:' || s.id || ':' || i.package_id || ':' || i.version || ':' || i.drift,
                h.id, h.name, i.id, s.container, s.location, p.ecosystem, p.name, i.version,
                i.latest, i.drift
         FROM installed i
         JOIN sources s ON s.id = i.source_id
         JOIN hosts h ON h.id = s.host_id
         JOIN packages p ON p.id = i.package_id
         WHERE i.counted = 1
           AND i.drift IN (SELECT value FROM json_each(:classes))
           AND (:changed IS NULL OR i.id IN (SELECT value FROM json_each(:changed)))
           AND (:ecosystems IS NULL OR p.ecosystem IN (SELECT value FROM json_each(:ecosystems)))
           AND (:packages IS NULL
                OR p.ecosystem || ':' || p.name IN (SELECT value FROM json_each(:packages)))
           AND h.id IN {visible}
           AND CASE :hosts
                 WHEN 'mine' THEN EXISTS (SELECT 1 FROM host_owners o
                                          WHERE o.host_id = h.id AND o.user_id = :viewer)
                 WHEN 'chosen' THEN EXISTS (SELECT 1 FROM alert_rule_targets t
                                            WHERE t.rule_id = :rule
                                              AND (t.host_id = h.id
                                                   OR t.environment_id = h.environment_id))
                 ELSE 1
               END
         ORDER BY h.name, p.name, s.id",
        visible = Viewer::VISIBLE
    ))?
    .query_map(
        named_params! {
            ":classes": rule.min_drift.classes(),
            ":changed": changed,
            ":ecosystems": rule.ecosystems,
            ":packages": rule.packages,
            ":hosts": rule.hosts,
            ":rule": rule.id,
            ":viewer": rule.user_id,
        },
        |row| {
            let container: String = row.get(4)?;
            let location: String = row.get(5)?;
            let ecosystem: String = row.get(6)?;
            Ok(Gap {
                key: row.get(0)?,
                host_id: row.get(1)?,
                host_name: row.get(2)?,
                installed_id: Some(row.get(3)?),
                kind: GapKind::Drift {
                    source_label: crate::ingest::source_label(&container, &location, &ecosystem),
                    ecosystem,
                    package: row.get(7)?,
                    installed: row.get(8)?,
                    latest: row.get(9)?,
                    class: row.get(10)?,
                },
            })
        },
    )?
    .collect()
}

/// Hosts the rule's owner sees that last reported before `stale_before`. A host that has never
/// reported has no episode to key on and is not matched.
fn stale_gaps(
    conn: &Connection,
    rule: &AlertRule,
    stale_before: i64,
) -> rusqlite::Result<Vec<Gap>> {
    if !rule.include_stale {
        return Ok(Vec::new());
    }
    conn.prepare_cached(&format!(
        "SELECT 's:' || h.id || ':' || h.last_report_at, h.id, h.name, h.last_report_at
         FROM hosts h
         WHERE h.last_report_at < :stale_before
           AND h.id IN {visible}
           AND CASE :hosts
                 WHEN 'mine' THEN EXISTS (SELECT 1 FROM host_owners o
                                          WHERE o.host_id = h.id AND o.user_id = :viewer)
                 WHEN 'chosen' THEN EXISTS (SELECT 1 FROM alert_rule_targets t
                                            WHERE t.rule_id = :rule
                                              AND (t.host_id = h.id
                                                   OR t.environment_id = h.environment_id))
                 ELSE 1
               END
         ORDER BY h.name",
        visible = Viewer::VISIBLE
    ))?
    .query_map(
        named_params! {
            ":stale_before": stale_before,
            ":hosts": rule.hosts,
            ":rule": rule.id,
            ":viewer": rule.user_id,
        },
        |row| {
            Ok(Gap {
                key: row.get(0)?,
                host_id: row.get(1)?,
                host_name: row.get(2)?,
                installed_id: None,
                kind: GapKind::Stale {
                    last_report_at: row.get(3)?,
                },
            })
        },
    )?
    .collect()
}

/// Everything the rule matches right now. Delivery re-checks pending items against this.
pub(super) fn open_gaps(
    conn: &Connection,
    rule: &AlertRule,
    stale_before: i64,
) -> rusqlite::Result<Vec<Gap>> {
    let mut gaps = drift_gaps(conn, rule, None)?;
    gaps.extend(stale_gaps(conn, rule, stale_before)?);
    Ok(gaps)
}

/// `INSERT OR IGNORE` is what makes an alert fire once per gap. While a rule is muted, and for
/// baselines, the gap is recorded as suppressed so it never fires.
fn record(
    conn: &Connection,
    rule: &AlertRule,
    gaps: &[Gap],
    suppressed: bool,
    now: i64,
) -> rusqlite::Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO alert_items
             (rule_id, gap_key, host_id, installed_id, matched_at, suppressed)
         VALUES (:rule, :key, :host, :installed, :now, :suppressed)",
    )?;
    for gap in gaps {
        insert.execute(named_params! {
            ":rule": rule.id,
            ":key": gap.key,
            ":host": gap.host_id,
            ":installed": gap.installed_id,
            ":now": now,
            ":suppressed": suppressed || rule.is_muted(now),
        })?;
    }
    Ok(())
}

/// Matches the installed rows whose derived values `drift::recompute` just changed.
pub fn match_changed(conn: &Connection, changed: &[i64], now: i64) -> rusqlite::Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    let changed_json = serde_json::to_string(changed).expect("integers serialize to JSON");
    for rule in AlertRule::load_all(conn)? {
        let gaps = drift_gaps(conn, &rule, Some(&changed_json))?;
        record(conn, &rule, &gaps, false, now)?;
    }
    Ok(())
}

/// Matches stale hosts; runs every 15 minutes.
pub fn match_stale(conn: &Connection, stale_before: i64, now: i64) -> rusqlite::Result<()> {
    for rule in AlertRule::load_all(conn)? {
        let gaps = stale_gaps(conn, &rule, stale_before)?;
        record(conn, &rule, &gaps, false, now)?;
    }
    Ok(())
}

/// Suppresses everything the rule matches now, so a new or edited rule announces only drift
/// that appears afterwards.
pub fn baseline(
    conn: &Connection,
    rule_id: i64,
    stale_before: i64,
    now: i64,
) -> rusqlite::Result<()> {
    let rule = AlertRule::load(conn, rule_id)?;
    let gaps = open_gaps(conn, &rule, stale_before)?;
    record(conn, &rule, &gaps, true, now)
}
