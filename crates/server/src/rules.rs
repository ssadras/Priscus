//! Rule validation and matching (R1–R4, architecture 8.6). Matching is pure: the caller loads the
//! rules for one package and describes the row, and `winning` picks the rule that applies.

use std::fmt;
use std::str::FromStr;

use rusqlite::types::Type;
use rusqlite::{Connection, Row, named_params};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

use crate::ecosystem::Drift;

/// A pin range such as `3.*` or `3.1.*`: the leading numeric components a version must have.
#[derive(Debug, Clone, PartialEq, Eq, TS)]
#[ts(type = "string")]
pub struct VersionRange(Vec<u64>);

impl VersionRange {
    pub fn prefix(&self) -> &[u64] {
        &self.0
    }
}

impl FromStr for VersionRange {
    type Err = String;

    fn from_str(text: &str) -> Result<VersionRange, String> {
        let invalid = || {
            format!(
                "invalid pin range {text:?}: expected numbers followed by \".*\", like \"3.*\" or \"3.1.*\""
            )
        };
        let numbers = text.strip_suffix(".*").ok_or_else(invalid)?;
        numbers
            .split('.')
            .map(|part| {
                let digits = part.bytes().all(|b| b.is_ascii_digit());
                digits
                    .then(|| part.parse().ok())
                    .flatten()
                    .ok_or_else(invalid)
            })
            .collect::<Result<_, _>>()
            .map(VersionRange)
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for number in &self.0 {
            write!(f, "{number}.")?;
        }
        f.write_str("*")
    }
}

impl Serialize for VersionRange {
    fn serialize<S: Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for VersionRange {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<VersionRange, D::Error> {
        String::deserialize(input)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// What a rule does to the rows it applies to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(optional_fields = nullable)]
pub enum Effect {
    /// Hides the row from counts and alerts. `None` means every class.
    Ignore { classes: Option<Vec<Drift>> },
    /// Accepts the highest version inside `range` as the latest.
    Pin { range: VersionRange },
    /// Hides the row until `until` passes or the latest version differs from `until_latest`.
    Snooze {
        #[serde(default, with = "unix_as_rfc3339")]
        #[ts(type = "string | null")]
        until: Option<i64>,
        until_latest: Option<String>,
    },
}

/// Snooze deadlines travel as RFC 3339 strings and live as Unix seconds (architecture 7.2).
mod unix_as_rfc3339 {
    use super::*;

    pub fn serialize<S: Serializer>(until: &Option<i64>, out: S) -> Result<S::Ok, S::Error> {
        let text = until.map(|secs| {
            jiff::Timestamp::from_second(secs)
                .map_err(serde::ser::Error::custom)
                .map(|at| at.to_string())
        });
        text.transpose()?.serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Option<i64>, D::Error> {
        let text = Option::<String>::deserialize(input)?;
        text.map(|text| {
            text.parse::<jiff::Timestamp>()
                .map(|at| at.as_second())
                .map_err(serde::de::Error::custom)
        })
        .transpose()
    }
}

impl Effect {
    pub fn kind(&self) -> &'static str {
        match self {
            Effect::Ignore { .. } => "ignore",
            Effect::Pin { .. } => "pin",
            Effect::Snooze { .. } => "snooze",
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Effect::Ignore {
                classes: Some(classes),
            } if classes.is_empty()
                || classes
                    .iter()
                    .any(|class| !matches!(class, Drift::Patch | Drift::Minor | Drift::Major)) =>
            {
                Err("ignore classes must be a non-empty set of patch, minor and major".into())
            }
            Effect::Snooze {
                until: None,
                until_latest: None,
            } => Err("a snooze needs until, until_latest or both".into()),
            _ => Ok(()),
        }
    }

    /// Within one scope, `ignore` beats `pin` beats `snooze`.
    fn precedence(&self) -> u8 {
        match self {
            Effect::Ignore { .. } => 2,
            Effect::Pin { .. } => 1,
            Effect::Snooze { .. } => 0,
        }
    }

    fn is_active(&self, row: &RowContext) -> bool {
        match self {
            Effect::Ignore { classes } => classes
                .as_ref()
                .is_none_or(|classes| classes.contains(&row.drift)),
            Effect::Pin { .. } => true,
            Effect::Snooze {
                until,
                until_latest,
            } => {
                until.is_none_or(|until| row.now < until)
                    && until_latest
                        .as_deref()
                        .is_none_or(|snoozed| row.latest == Some(snoozed))
            }
        }
    }

    /// Reads the `kind`, `classes`, `range`, `until` and `until_latest` columns of `rules`.
    pub fn from_columns(columns: EffectColumns) -> Result<Effect, String> {
        let missing = |column: &str| format!("a {} rule has no {column}", columns.kind);
        match columns.kind.as_str() {
            "ignore" => {
                let classes = columns
                    .classes
                    .map(|json| serde_json::from_str(&json).map_err(|e| format!("classes: {e}")))
                    .transpose()?;
                Ok(Effect::Ignore { classes })
            }
            "pin" => {
                let range = columns.range.ok_or_else(|| missing("range"))?;
                Ok(Effect::Pin {
                    range: range.parse()?,
                })
            }
            "snooze" => Ok(Effect::Snooze {
                until: columns.until,
                until_latest: columns.until_latest,
            }),
            other => Err(format!("unknown rule kind {other:?}")),
        }
    }

    pub fn columns(&self) -> EffectColumns {
        let mut columns = EffectColumns {
            kind: self.kind().to_owned(),
            ..EffectColumns::default()
        };
        match self {
            Effect::Ignore { classes } => {
                columns.classes = classes
                    .as_ref()
                    .map(|classes| serde_json::to_string(classes).expect("classes serialize"));
            }
            Effect::Pin { range } => columns.range = Some(range.to_string()),
            Effect::Snooze {
                until,
                until_latest,
            } => {
                columns.until = *until;
                columns.until_latest = until_latest.clone();
            }
        }
        columns
    }
}

/// An effect as the `rules` table stores it.
#[derive(Debug, Default)]
pub struct EffectColumns {
    pub kind: String,
    pub classes: Option<String>,
    pub range: Option<String>,
    pub until: Option<i64>,
    pub until_latest: Option<String>,
}

/// Where a rule applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The package on every host the author owns.
    Owned,
    Environment(i64),
    Host(i64),
    Source(i64),
}

impl Scope {
    /// The most specific scope wins.
    fn specificity(self) -> u8 {
        match self {
            Scope::Source(_) => 3,
            Scope::Host(_) => 2,
            Scope::Environment(_) => 1,
            Scope::Owned => 0,
        }
    }

    fn covers(self, place: &Place) -> bool {
        match self {
            Scope::Owned => true,
            Scope::Environment(id) => place.environment_id == Some(id),
            Scope::Host(id) => place.host_id == id,
            Scope::Source(id) => place.source_id == id,
        }
    }

    /// Reads the `scope`, `environment_id`, `host_id` and `source_id` columns of `rules`.
    pub fn from_columns(columns: ScopeColumns) -> Result<Scope, String> {
        let id = |column: &str, id: Option<i64>| {
            id.ok_or_else(|| format!("a {} rule has no {column}", columns.kind))
        };
        match columns.kind.as_str() {
            "owned" => Ok(Scope::Owned),
            "environment" => Ok(Scope::Environment(id(
                "environment_id",
                columns.environment_id,
            )?)),
            "host" => Ok(Scope::Host(id("host_id", columns.host_id)?)),
            "source" => Ok(Scope::Source(id("source_id", columns.source_id)?)),
            other => Err(format!("unknown rule scope {other:?}")),
        }
    }

    pub fn columns(self) -> ScopeColumns {
        let mut columns = ScopeColumns::default();
        match self {
            Scope::Owned => "owned".clone_into(&mut columns.kind),
            Scope::Environment(id) => {
                "environment".clone_into(&mut columns.kind);
                columns.environment_id = Some(id);
            }
            Scope::Host(id) => {
                "host".clone_into(&mut columns.kind);
                columns.host_id = Some(id);
            }
            Scope::Source(id) => {
                "source".clone_into(&mut columns.kind);
                columns.source_id = Some(id);
            }
        }
        columns
    }
}

/// A scope as the `rules` table stores it.
#[derive(Debug, Default)]
pub struct ScopeColumns {
    pub kind: String,
    pub environment_id: Option<i64>,
    pub host_id: Option<i64>,
    pub source_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub id: i64,
    pub ecosystem: String,
    /// The normalized package name.
    pub package: String,
    pub scope: Scope,
    pub effect: Effect,
    pub reason: Option<String>,
    pub author_id: i64,
    pub created_at: i64,
}

fn corrupt(error: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, error.into())
}

impl Rule {
    /// Reads the columns of `rules` by name, so the row may carry joined columns as well.
    pub fn from_row(row: &Row) -> rusqlite::Result<Rule> {
        let scope = Scope::from_columns(ScopeColumns {
            kind: row.get("scope")?,
            environment_id: row.get("environment_id")?,
            host_id: row.get("host_id")?,
            source_id: row.get("source_id")?,
        })
        .map_err(corrupt)?;
        let effect = Effect::from_columns(EffectColumns {
            kind: row.get("kind")?,
            classes: row.get("classes")?,
            range: row.get("range")?,
            until: row.get("until")?,
            until_latest: row.get("until_latest")?,
        })
        .map_err(corrupt)?;
        Ok(Rule {
            id: row.get("id")?,
            ecosystem: row.get("ecosystem")?,
            package: row.get("package")?,
            scope,
            effect,
            reason: row.get("reason")?,
            author_id: row.get("author_id")?,
            created_at: row.get("created_at")?,
        })
    }
}

/// Where one installed row lives: what a rule's scope is matched against.
pub struct Place<'a> {
    pub source_id: i64,
    pub host_id: i64,
    pub environment_id: Option<i64>,
    pub host_owners: &'a [i64],
}

/// One installed row as the rules see it. `drift` is the class against the true latest, before
/// any pin.
pub struct RowContext<'a> {
    pub place: &'a Place<'a>,
    pub drift: Drift,
    pub latest: Option<&'a str>,
    pub now: i64,
}

impl Rule {
    /// A rule applies only while its author owns the host, and only where its scope and its
    /// effect reach the row.
    fn applies_to(&self, row: &RowContext) -> bool {
        row.place.host_owners.contains(&self.author_id)
            && self.scope.covers(row.place)
            && self.effect.is_active(row)
    }
}

/// The rule that decides `row`, among the rules for its package. Of equal rules the newest wins,
/// so `rules` must be ordered by id.
pub fn winning<'a>(rules: &'a [Rule], row: &RowContext) -> Option<&'a Rule> {
    rules
        .iter()
        .filter(|rule| rule.applies_to(row))
        .max_by_key(|rule| (rule.scope.specificity(), rule.effect.precedence()))
}

/// The rules for one package, oldest first.
pub fn for_package(
    conn: &Connection,
    ecosystem: &str,
    package: &str,
) -> rusqlite::Result<Vec<Rule>> {
    conn.prepare_cached(
        "SELECT * FROM rules WHERE ecosystem = :ecosystem AND package = :package ORDER BY id",
    )?
    .query_map(
        named_params! { ":ecosystem": ecosystem, ":package": package },
        Rule::from_row,
    )?
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTHOR: i64 = 7;
    const OTHER: i64 = 8;
    const PLACE: Place = Place {
        source_id: 10,
        host_id: 20,
        environment_id: Some(30),
        host_owners: &[AUTHOR],
    };

    fn rule(id: i64, scope: Scope, effect: Effect) -> Rule {
        Rule {
            id,
            ecosystem: "pypi".into(),
            package: "django".into(),
            scope,
            effect,
            reason: None,
            author_id: AUTHOR,
            created_at: 0,
        }
    }

    fn ignore() -> Effect {
        Effect::Ignore { classes: None }
    }

    fn pin(range: &str) -> Effect {
        Effect::Pin {
            range: range.parse().unwrap(),
        }
    }

    fn snooze(until: Option<i64>, until_latest: Option<&str>) -> Effect {
        Effect::Snooze {
            until,
            until_latest: until_latest.map(str::to_owned),
        }
    }

    fn row(drift: Drift, latest: &str, now: i64) -> RowContext<'_> {
        RowContext {
            place: &PLACE,
            drift,
            latest: Some(latest),
            now,
        }
    }

    fn winner(rules: &[Rule], row: &RowContext) -> Option<i64> {
        winning(rules, row).map(|rule| rule.id)
    }

    #[test]
    fn pin_ranges_need_numbers_and_a_trailing_wildcard() {
        for (text, valid) in [
            ("3.*", true),
            ("3.1.*", true),
            ("10.20.30.*", true),
            ("*", false),
            (".*", false),
            ("3", false),
            ("3.", false),
            ("3.x.*", false),
            ("3.*.1", false),
            ("3..1.*", false),
            ("+3.*", false),
            ("-3.*", false),
            ("", false),
        ] {
            assert_eq!(text.parse::<VersionRange>().is_ok(), valid, "{text:?}");
        }
        let range: VersionRange = "3.1.*".parse().unwrap();
        assert_eq!(
            (range.prefix(), range.to_string()),
            (&[3, 1][..], "3.1.*".into())
        );
    }

    #[test]
    fn effects_are_validated_by_kind() {
        for (effect, valid) in [
            (ignore(), true),
            (
                Effect::Ignore {
                    classes: Some(vec![Drift::Major, Drift::Patch]),
                },
                true,
            ),
            (
                Effect::Ignore {
                    classes: Some(vec![]),
                },
                false,
            ),
            (
                Effect::Ignore {
                    classes: Some(vec![Drift::Unknown]),
                },
                false,
            ),
            (
                Effect::Ignore {
                    classes: Some(vec![Drift::Current]),
                },
                false,
            ),
            (pin("3.*"), true),
            (snooze(Some(5), None), true),
            (snooze(None, Some("2.0")), true),
            (snooze(Some(5), Some("2.0")), true),
            (snooze(None, None), false),
        ] {
            assert_eq!(effect.validate().is_ok(), valid, "{effect:?}");
        }
    }

    #[test]
    fn effects_round_trip_through_json_and_columns() {
        for effect in [
            Effect::Ignore {
                classes: Some(vec![Drift::Minor]),
            },
            ignore(),
            pin("3.1.*"),
            snooze(Some(1_800_000_000), Some("2.0")),
        ] {
            let json = serde_json::to_string(&effect).unwrap();
            assert_eq!(
                serde_json::from_str::<Effect>(&json).unwrap(),
                effect,
                "{json}"
            );
            assert_eq!(Effect::from_columns(effect.columns()).unwrap(), effect);
        }
        let snoozed = serde_json::json!({ "kind": "snooze", "until": "2026-12-31T00:00:00Z" });
        assert_eq!(
            serde_json::from_value::<Effect>(snoozed).unwrap(),
            snooze(Some(1_798_675_200), None)
        );
    }

    #[test]
    fn r1_the_most_specific_scope_wins() {
        let rules = [
            rule(1, Scope::Owned, snooze(Some(9), None)),
            rule(2, Scope::Environment(30), ignore()),
            rule(3, Scope::Host(20), pin("1.*")),
            rule(4, Scope::Source(10), snooze(Some(9), None)),
        ];
        let at = row(Drift::Major, "2.0", 0);
        assert_eq!(winner(&rules, &at), Some(4));
        assert_eq!(winner(&rules[..3], &at), Some(3));
        assert_eq!(winner(&rules[..2], &at), Some(2));
        assert_eq!(winner(&rules[..1], &at), Some(1));
        assert_eq!(winner(&[], &at), None);
    }

    #[test]
    fn within_a_scope_ignore_beats_pin_beats_snooze() {
        let rules = [
            rule(1, Scope::Host(20), snooze(Some(9), None)),
            rule(2, Scope::Host(20), pin("1.*")),
            rule(3, Scope::Host(20), ignore()),
        ];
        let at = row(Drift::Major, "2.0", 0);
        assert_eq!(winner(&rules, &at), Some(3));
        assert_eq!(winner(&rules[..2], &at), Some(2));
        assert_eq!(winner(&rules[..1], &at), Some(1));
    }

    #[test]
    fn the_newest_of_two_equal_rules_wins() {
        let rules = [
            rule(1, Scope::Host(20), pin("1.*")),
            rule(2, Scope::Host(20), pin("2.*")),
        ];
        assert_eq!(winner(&rules, &row(Drift::Major, "3.0", 0)), Some(2));
    }

    #[test]
    fn rules_apply_only_where_their_scope_reaches() {
        let at = row(Drift::Major, "2.0", 0);
        for scope in [Scope::Environment(31), Scope::Host(21), Scope::Source(11)] {
            assert_eq!(winner(&[rule(1, scope, ignore())], &at), None, "{scope:?}");
        }
        let no_environment = Place {
            environment_id: None,
            ..PLACE
        };
        let at = RowContext {
            place: &no_environment,
            ..row(Drift::Major, "2.0", 0)
        };
        assert_eq!(
            winner(&[rule(1, Scope::Environment(30), ignore())], &at),
            None
        );
    }

    #[test]
    fn a_rule_stops_applying_once_its_author_no_longer_owns_the_host() {
        let rules = [
            rule(1, Scope::Owned, ignore()),
            rule(2, Scope::Host(20), ignore()),
        ];
        let others = Place {
            host_owners: &[OTHER],
            ..PLACE
        };
        let at = RowContext {
            place: &others,
            ..row(Drift::Major, "2.0", 0)
        };
        assert_eq!(winner(&rules, &at), None);
        let both = Place {
            host_owners: &[OTHER, AUTHOR],
            ..PLACE
        };
        let at = RowContext {
            place: &both,
            ..row(Drift::Major, "2.0", 0)
        };
        assert_eq!(winner(&rules, &at), Some(2));
    }

    #[test]
    fn r1_ignore_with_classes_applies_only_to_those_classes() {
        let rules = [rule(
            1,
            Scope::Owned,
            Effect::Ignore {
                classes: Some(vec![Drift::Major]),
            },
        )];
        for (drift, want) in [
            (Drift::Major, Some(1)),
            (Drift::Minor, None),
            (Drift::Patch, None),
        ] {
            assert_eq!(winner(&rules, &row(drift, "2.0", 0)), want, "{drift:?}");
        }
    }

    #[test]
    fn r3_a_snooze_with_a_date_ends_at_that_date() {
        let rules = [rule(1, Scope::Owned, snooze(Some(100), None))];
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.0", 99)), Some(1));
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.0", 100)), None);
    }

    #[test]
    fn r3_a_snooze_until_newer_ends_when_the_latest_changes() {
        let rules = [rule(1, Scope::Owned, snooze(None, Some("2.0")))];
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.0", 0)), Some(1));
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.1", 0)), None);
        let unknown_latest = RowContext {
            latest: None,
            ..row(Drift::Unknown, "", 0)
        };
        assert_eq!(winner(&rules, &unknown_latest), None);
    }

    #[test]
    fn r3_a_snooze_with_both_ends_at_the_first_of_them() {
        let rules = [rule(1, Scope::Owned, snooze(Some(100), Some("2.0")))];
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.0", 50)), Some(1));
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.0", 100)), None);
        assert_eq!(winner(&rules, &row(Drift::Minor, "2.1", 50)), None);
    }

    #[test]
    fn an_ended_snooze_lets_a_weaker_rule_apply() {
        let rules = [
            rule(1, Scope::Owned, pin("1.*")),
            rule(2, Scope::Host(20), snooze(Some(100), None)),
        ];
        assert_eq!(winner(&rules, &row(Drift::Major, "2.0", 50)), Some(2));
        assert_eq!(winner(&rules, &row(Drift::Major, "2.0", 100)), Some(1));
    }
}
