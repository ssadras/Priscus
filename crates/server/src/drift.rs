use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, named_params};
use tracing::{error, info};

use crate::db::Db;
use crate::ecosystem::pep440;
use crate::ecosystem::upstream::{Release, Upstream};
use crate::ecosystem::{self, Drift, Ecosystem};
use crate::now;
use crate::rules::{self, Effect, Place, RowContext, Rule};

const RECOMPUTE_ALL_EVERY: Duration = Duration::from_secs(3600);

pub enum Scope {
    Host(i64),
    Packages(Vec<i64>),
    All,
}

/// What `derive` needs to know about one installed row and its upstream data.
struct Input<'a> {
    installed: &'a str,
    candidate: Option<&'a str>,
    /// The newest version in the source's repository indexes, for rows without a candidate.
    repo_latest: Option<&'a str>,
    releases: &'a [Release],
    latest_tag: Option<&'a str>,
    /// `major.minor` of the source's Python, from its channel.
    python: Option<&'a str>,
    direct: Option<bool>,
    behind_since: Option<i64>,
    place: Place<'a>,
    /// The rules for the row's package, oldest first.
    rules: &'a [Rule],
    now: i64,
}

#[derive(Debug, PartialEq)]
struct Derived {
    latest: Option<String>,
    latest_in_major: Option<String>,
    releases_behind: Option<i64>,
    drift: Drift,
    behind_since: Option<i64>,
    rule_id: Option<i64>,
    effect: Option<&'static str>,
    counted: bool,
}

struct Candidate<'a> {
    version: &'a str,
    released_at: Option<i64>,
}

/// Recomputes the derived columns of the installed rows in `scope` and returns the ids of
/// those that changed. Alert rules match those rows in the same transaction.
pub fn recompute(conn: &Connection, scope: Scope, now: i64) -> rusqlite::Result<Vec<i64>> {
    let mut rows = Vec::new();
    let mut select = conn.prepare_cached(
        "SELECT i.id, i.package_id, p.ecosystem, i.version, i.candidate, i.direct,
                json_extract(s.channel, '$.python'),
                i.latest, i.latest_in_major, i.releases_behind, i.drift, i.behind_since, i.counted,
                p.name, s.id, s.host_id, h.environment_id, i.rule_id, i.effect, s.channel, h.arch
         FROM installed i
         JOIN packages p ON p.id = i.package_id
         JOIN sources s ON s.id = i.source_id
         JOIN hosts h ON h.id = s.host_id
         WHERE (:host IS NULL OR s.host_id = :host)
           AND (:package IS NULL OR i.package_id = :package)",
    )?;
    let mut load = |host: Option<i64>, package: Option<i64>| -> rusqlite::Result<()> {
        let found = select.query_map(
            named_params! { ":host": host, ":package": package },
            |row| {
                Ok(Row {
                    id: row.get(0)?,
                    package_id: row.get(1)?,
                    package: row.get(13)?,
                    source_id: row.get(14)?,
                    host_id: row.get(15)?,
                    environment_id: row.get(16)?,
                    ecosystem: row.get(2)?,
                    version: row.get(3)?,
                    candidate: row.get(4)?,
                    direct: row.get(5)?,
                    python: row.get(6)?,
                    channel: row.get(19)?,
                    arch: row.get(20)?,
                    stored: Stored {
                        latest: row.get(7)?,
                        latest_in_major: row.get(8)?,
                        releases_behind: row.get(9)?,
                        drift: row.get(10)?,
                        behind_since: row.get(11)?,
                        counted: row.get(12)?,
                        rule_id: row.get(17)?,
                        effect: row.get(18)?,
                    },
                })
            },
        )?;
        for row in found {
            rows.push(row?);
        }
        Ok(())
    };
    match scope {
        Scope::Host(id) => load(Some(id), None)?,
        Scope::Packages(ids) => ids.into_iter().try_for_each(|id| load(None, Some(id)))?,
        Scope::All => load(None, None)?,
    }

    let mut update = conn.prepare_cached(
        "UPDATE installed
         SET latest = :latest, latest_in_major = :latest_in_major,
             releases_behind = :releases_behind, drift = :drift,
             behind_since = :behind_since, rule_id = :rule_id, effect = :effect,
             counted = :counted
         WHERE id = :id",
    )?;
    let mut upstreams: HashMap<i64, StoredUpstream> = HashMap::new();
    let mut rules: HashMap<i64, Vec<Rule>> = HashMap::new();
    let mut owners: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut indexes: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut changed = Vec::new();
    for row in rows {
        let Some(ecosystem) = ecosystem::find(&row.ecosystem) else {
            continue;
        };
        let upstream = cached(&mut upstreams, row.package_id, || {
            load_upstream(conn, row.package_id)
        })?;
        let rules = cached(&mut rules, row.package_id, || {
            rules::for_package(conn, &row.ecosystem, &row.package)
        })?;
        let host_owners = cached(&mut owners, row.host_id, || load_owners(conn, row.host_id))?;
        let repo_latest = match row.candidate {
            Some(_) => None,
            None => {
                let index_ids = cached(&mut indexes, row.source_id, || {
                    source_indexes(conn, ecosystem, row.channel.as_deref(), row.arch.as_deref())
                })?;
                newest_in_indexes(conn, ecosystem, index_ids, &row.package)?
            }
        };
        let derived = derive(
            ecosystem,
            &Input {
                installed: &row.version,
                candidate: row.candidate.as_deref(),
                repo_latest: repo_latest.as_deref(),
                releases: &upstream.releases,
                latest_tag: upstream.latest_tag.as_deref(),
                python: row.python.as_deref(),
                direct: row.direct,
                behind_since: row.stored.behind_since,
                place: Place {
                    source_id: row.source_id,
                    host_id: row.host_id,
                    environment_id: row.environment_id,
                    host_owners,
                },
                rules,
                now,
            },
        );
        if row.stored.matches(&derived) {
            continue;
        }
        update.execute(named_params! {
            ":id": row.id,
            ":latest": derived.latest,
            ":latest_in_major": derived.latest_in_major,
            ":releases_behind": derived.releases_behind,
            ":drift": derived.drift.as_str(),
            ":behind_since": derived.behind_since,
            ":rule_id": derived.rule_id,
            ":effect": derived.effect,
            ":counted": derived.counted,
        })?;
        changed.push(row.id);
    }
    crate::alerts::match_changed(conn, &changed, now)?;
    Ok(changed)
}

/// Runs `recompute(All)` every hour, which also expires snoozes on time.
pub async fn recompute_hourly(db: Arc<Db>) {
    let mut ticks = tokio::time::interval(RECOMPUTE_ALL_EVERY);
    loop {
        ticks.tick().await;
        match db.write(|conn| recompute(conn, Scope::All, now())).await {
            Ok(changed) => info!(changed = changed.len(), "drift recomputed for all rows"),
            Err(error) => error!(%error, "recomputing drift for all rows"),
        }
    }
}

struct Row {
    id: i64,
    package_id: i64,
    package: String,
    source_id: i64,
    host_id: i64,
    environment_id: Option<i64>,
    ecosystem: String,
    version: String,
    candidate: Option<String>,
    direct: Option<bool>,
    python: Option<String>,
    channel: Option<String>,
    arch: Option<String>,
    stored: Stored,
}

/// The derived columns as they are in the database now.
struct Stored {
    latest: Option<String>,
    latest_in_major: Option<String>,
    releases_behind: Option<i64>,
    drift: String,
    behind_since: Option<i64>,
    rule_id: Option<i64>,
    effect: Option<String>,
    counted: bool,
}

impl Stored {
    fn matches(&self, derived: &Derived) -> bool {
        self.latest == derived.latest
            && self.latest_in_major == derived.latest_in_major
            && self.releases_behind == derived.releases_behind
            && self.drift == derived.drift.as_str()
            && self.behind_since == derived.behind_since
            && self.rule_id == derived.rule_id
            && self.effect.as_deref() == derived.effect
            && self.counted == derived.counted
    }
}

/// The value for `key`, loading it on first use.
fn cached<K: Hash + Eq, V>(
    map: &mut HashMap<K, V>,
    key: K,
    load: impl FnOnce() -> rusqlite::Result<V>,
) -> rusqlite::Result<&V> {
    match map.entry(key) {
        Entry::Occupied(known) => Ok(known.into_mut()),
        Entry::Vacant(unseen) => Ok(unseen.insert(load()?)),
    }
}

fn load_owners(conn: &Connection, host_id: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached("SELECT user_id FROM host_owners WHERE host_id = :host")?
        .query_map(named_params! { ":host": host_id }, |row| row.get(0))?
        .collect()
}

/// The ids of the stored indexes of the repositories the source's channel names.
fn source_indexes(
    conn: &Connection,
    ecosystem: &dyn Ecosystem,
    channel: Option<&str>,
    arch: Option<&str>,
) -> rusqlite::Result<Vec<i64>> {
    let (Some(channel), Some(arch)) = (channel, arch) else {
        return Ok(Vec::new());
    };
    let urls = ecosystem
        .upstream()
        .index_urls(channel, arch)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e)))?;
    let mut select = conn.prepare_cached("SELECT id FROM repo_indexes WHERE url = :url")?;
    urls.iter()
        .filter_map(|url| {
            select
                .query_row(named_params! { ":url": url }, |row| row.get(0))
                .optional()
                .transpose()
        })
        .collect()
}

fn newest_in_indexes(
    conn: &Connection,
    ecosystem: &dyn Ecosystem,
    index_ids: &[i64],
    package: &str,
) -> rusqlite::Result<Option<String>> {
    let mut select = conn.prepare_cached(
        "SELECT version FROM repo_index_entries WHERE index_id = :index AND name = :name",
    )?;
    let mut newest: Option<String> = None;
    for index_id in index_ids {
        let listed: Option<Option<String>> = select
            .query_row(
                named_params! { ":index": index_id, ":name": package },
                |row| row.get(0),
            )
            .optional()?;
        let Some(Some(version)) = listed else {
            continue;
        };
        let is_newer = newest
            .as_deref()
            .is_none_or(|known| ecosystem.compare(&version, known) == Some(Ordering::Greater));
        if is_newer {
            newest = Some(version);
        }
    }
    Ok(newest)
}

struct StoredUpstream {
    releases: Vec<Release>,
    latest_tag: Option<String>,
}

fn load_upstream(conn: &Connection, package_id: i64) -> rusqlite::Result<StoredUpstream> {
    let stored = conn
        .prepare_cached("SELECT releases, latest_tag FROM upstream WHERE package_id = :package")?
        .query_row(named_params! { ":package": package_id }, |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get(1)?))
        })
        .optional()?;
    let Some((releases, latest_tag)) = stored else {
        return Ok(StoredUpstream {
            releases: Vec::new(),
            latest_tag: None,
        });
    };
    let releases = match releases {
        Some(json) => serde_json::from_str(&json)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e)))?,
        None => Vec::new(),
    };
    Ok(StoredUpstream {
        releases,
        latest_tag,
    })
}

fn derive(ecosystem: &dyn Ecosystem, input: &Input) -> Derived {
    let installed = input.installed;
    let is_registry = matches!(ecosystem.upstream(), Upstream::Registry { .. });
    let candidates = candidates(ecosystem, input, is_registry);
    let is_newer = |version: &str| ecosystem.compare(installed, version) == Some(Ordering::Less);

    // Registry candidates are ascending, so the last one is the highest.
    let highest = candidates.last().map(|c| c.version);
    // `npm outdated` follows the registry's own pointer, but only for stable installs.
    let latest = match input.latest_tag {
        Some(tag) if !ecosystem.is_prerelease(installed) => Some(tag),
        _ => highest,
    };
    let latest_drift = latest.map_or(Drift::Unknown, |latest| {
        ecosystem.classify(installed, latest)
    });

    let rule = rules::winning(
        input.rules,
        &RowContext {
            place: &input.place,
            drift: latest_drift,
            latest,
            now: input.now,
        },
    );
    let effect = rule.map(|rule| &rule.effect);
    // A pin accepts the highest version in its range. If none is newer, the installed version
    // is the newest the pin allows, so the row is current rather than unknown.
    let (effective_latest, drift) = match effect {
        Some(Effect::Pin { range }) => {
            let in_range = |version: &str| ecosystem.in_range(version, range.prefix());
            let pinned = candidates
                .iter()
                .rev()
                .map(|c| c.version)
                .find(|version| in_range(version))
                .or_else(|| in_range(installed).then_some(installed));
            let drift = pinned.map_or(Drift::Unknown, |pinned| {
                ecosystem.classify(installed, pinned)
            });
            (pinned, drift)
        }
        _ => (latest, latest_drift),
    };

    let latest_in_major = ecosystem.major(installed).and_then(|major| {
        let same_major = candidates
            .iter()
            .rev()
            .find(|c| ecosystem.major(c.version) == Some(major))?;
        is_newer(same_major.version).then(|| same_major.version.to_owned())
    });
    let releases_behind = effective_latest.filter(|_| is_registry).map(|latest| {
        let behind = candidates.iter().filter(|c| {
            is_newer(c.version) && ecosystem.compare(c.version, latest) != Some(Ordering::Greater)
        });
        behind.count() as i64
    });

    let is_behind = matches!(drift, Drift::Patch | Drift::Minor | Drift::Major);
    let behind_since = is_behind.then(|| {
        let first_newer = candidates.iter().find(|c| is_newer(c.version));
        first_newer
            .and_then(|c| c.released_at)
            .or(input.behind_since)
            .unwrap_or(input.now)
    });
    let hides = matches!(effect, Some(Effect::Ignore { .. } | Effect::Snooze { .. }));

    Derived {
        latest: latest.map(str::to_owned),
        latest_in_major,
        releases_behind,
        drift,
        behind_since,
        rule_id: rule.map(|rule| rule.id),
        effect: rule.map(|rule| rule.effect.kind()),
        counted: is_behind && input.direct != Some(false) && !hides,
    }
}

fn candidates<'a>(
    ecosystem: &dyn Ecosystem,
    input: &Input<'a>,
    is_registry: bool,
) -> Vec<Candidate<'a>> {
    if !is_registry {
        return input
            .candidate
            .or(input.repo_latest)
            .map(|version| Candidate {
                version,
                released_at: None,
            })
            .into_iter()
            .collect();
    }
    let allows_prerelease = ecosystem.is_prerelease(input.installed);
    let python = input.python.and_then(pep440::Version::parse);
    input
        .releases
        .iter()
        .filter(|r| !r.yanked && (allows_prerelease || !r.prerelease))
        .filter(|r| {
            // Like `pip list --outdated`, hide releases the interpreter cannot install.
            // A specifier that cannot be parsed admits, so one bad entry hides nothing.
            let requirement = r.requires_python.as_deref().zip(python.as_ref());
            requirement
                .is_none_or(|(spec, python)| pep440::specifiers_admit(spec, python).unwrap_or(true))
        })
        .map(|r| Candidate {
            version: &r.version,
            released_at: r.released_at,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Scope;

    fn release(version: &str, released_at: i64) -> Release {
        Release {
            version: version.into(),
            released_at: Some(released_at),
            prerelease: ecosystem::find("pypi").unwrap().is_prerelease(version),
            yanked: false,
            deprecated: false,
            requires_python: None,
        }
    }

    fn input<'a>(installed: &'a str, releases: &'a [Release]) -> Input<'a> {
        Input {
            installed,
            candidate: None,
            repo_latest: None,
            releases,
            latest_tag: None,
            python: None,
            direct: None,
            behind_since: None,
            place: Place {
                source_id: 1,
                host_id: 1,
                environment_id: None,
                host_owners: &[AUTHOR],
            },
            rules: &[],
            now: 1000,
        }
    }

    const AUTHOR: i64 = 7;

    fn rule(id: i64, effect: Effect) -> Rule {
        Rule {
            id,
            ecosystem: "pypi".into(),
            package: "flask".into(),
            scope: Scope::Host(1),
            effect,
            reason: None,
            author_id: AUTHOR,
            created_at: 0,
        }
    }

    fn pin(range: &str) -> Effect {
        Effect::Pin {
            range: range.parse().unwrap(),
        }
    }

    fn pypi(input: Input) -> Derived {
        derive(ecosystem::find("pypi").unwrap(), &input)
    }

    #[test]
    fn l2_prereleases_are_ignored_for_stable_installs() {
        let releases = [
            release("1.0", 10),
            release("1.1", 20),
            release("2.0rc1", 30),
        ];
        let derived = pypi(input("1.0", &releases));
        assert_eq!(derived.latest.as_deref(), Some("1.1"));
        assert_eq!(derived.drift, Drift::Minor);
    }

    #[test]
    fn l2_prerelease_installs_see_prereleases() {
        let releases = [release("1.0rc1", 10), release("1.0rc2", 20)];
        let derived = pypi(input("1.0rc1", &releases));
        assert_eq!(derived.latest.as_deref(), Some("1.0rc2"));
    }

    #[test]
    fn yanked_releases_are_not_candidates() {
        let mut releases = [release("1.0", 10), release("1.1", 20)];
        releases[1].yanked = true;
        let derived = pypi(input("1.0", &releases));
        assert_eq!(derived.latest.as_deref(), Some("1.0"));
        assert_eq!(derived.drift, Drift::Current);
    }

    #[test]
    fn requires_python_hides_releases_the_interpreter_cannot_install() {
        let mut releases = [release("1.0", 10), release("2.0", 20), release("3.0", 30)];
        releases[1].requires_python = Some(">=3.9".into());
        releases[2].requires_python = Some("not a specifier".into());
        let mut with_python = input("1.0", &releases);
        with_python.python = Some("3.8");
        let derived = pypi(with_python);
        assert_eq!(derived.latest.as_deref(), Some("3.0"), "bad spec admits");
        assert_eq!(derived.releases_behind, Some(1));
    }

    #[test]
    fn latest_in_major_stays_inside_the_installed_major() {
        let releases = [release("1.0", 10), release("1.4", 20), release("2.0", 30)];
        let derived = pypi(input("1.0", &releases));
        assert_eq!(derived.latest.as_deref(), Some("2.0"));
        assert_eq!(derived.latest_in_major.as_deref(), Some("1.4"));
        assert_eq!(derived.drift, Drift::Major);
        assert_eq!(derived.releases_behind, Some(2));
    }

    #[test]
    fn behind_since_is_the_release_date_of_the_first_newer_candidate() {
        let releases = [release("1.0", 10), release("1.1", 20), release("1.2", 30)];
        let mut behind = input("1.0", &releases);
        behind.behind_since = Some(5);
        assert_eq!(pypi(behind).behind_since, Some(20));
    }

    #[test]
    fn behind_since_keeps_the_first_sighting_without_dates() {
        let mut releases = [release("1.0", 10), release("1.1", 20)];
        releases[1].released_at = None;
        let first_time = pypi(input("1.0", &releases));
        assert_eq!(first_time.behind_since, Some(1000));
        let mut again = input("1.0", &releases);
        again.behind_since = Some(500);
        assert_eq!(pypi(again).behind_since, Some(500));
    }

    #[test]
    fn a_current_row_has_no_behind_since() {
        let releases = [release("1.0", 10)];
        let mut current = input("1.0", &releases);
        current.behind_since = Some(500);
        let derived = pypi(current);
        assert_eq!(
            (derived.drift, derived.behind_since),
            (Drift::Current, None)
        );
    }

    #[test]
    fn transitive_dependencies_are_not_counted() {
        let releases = [release("1.0", 10), release("1.1", 20)];
        for (direct, counted) in [(Some(true), true), (None, true), (Some(false), false)] {
            let mut row = input("1.0", &releases);
            row.direct = direct;
            assert_eq!(pypi(row).counted, counted, "direct = {direct:?}");
        }
    }

    #[test]
    fn no_upstream_data_is_unknown() {
        let derived = pypi(input("1.0", &[]));
        assert_eq!(derived.drift, Drift::Unknown);
        assert_eq!(derived.latest, None);
        assert!(!derived.counted);
    }

    #[test]
    fn npm_latest_tag_wins_for_stable_installs_only() {
        let npm = ecosystem::find("npm").unwrap();
        let releases = ["4.0.0", "5.0.0-beta.1", "5.0.0"].map(|v| Release {
            prerelease: npm.is_prerelease(v),
            ..release(v, 10)
        });
        let with_tag = |installed| {
            let mut row = input(installed, &releases);
            row.latest_tag = Some("4.0.0");
            derive(npm, &row)
        };
        assert_eq!(with_tag("3.0.0").latest.as_deref(), Some("4.0.0"));
        assert_eq!(with_tag("5.0.0-beta.1").latest.as_deref(), Some("5.0.0"));
    }

    #[test]
    fn l4_system_packages_use_the_host_candidate() {
        let deb = ecosystem::find("deb").unwrap();
        let mut row = input("1.2.3-1", &[]);
        row.candidate = Some("1.2.3-2");
        let derived = derive(deb, &row);
        assert_eq!(derived.latest.as_deref(), Some("1.2.3-2"));
        assert_eq!(derived.drift, Drift::Patch);
        assert_eq!(
            derived.releases_behind, None,
            "no version list for system packages"
        );
        assert_eq!(derived.behind_since, Some(1000));
        assert!(derived.counted);
    }

    #[test]
    fn a_missing_candidate_is_unknown() {
        let deb = ecosystem::find("deb").unwrap();
        assert_eq!(derive(deb, &input("1.0-1", &[])).drift, Drift::Unknown);
    }

    #[test]
    fn r2_pin_decides_drift_by_the_highest_version_in_range() {
        let releases = [
            release("1.0", 10),
            release("1.1", 20),
            release("2.0", 30),
            release("2.1", 40),
        ];
        let rules = [rule(3, pin("1.*"))];
        let mut row = input("1.0", &releases);
        row.rules = &rules;
        let derived = pypi(row);
        assert_eq!(
            derived.latest.as_deref(),
            Some("2.1"),
            "the true latest is kept"
        );
        assert_eq!(derived.drift, Drift::Minor);
        assert_eq!(derived.releases_behind, Some(1));
        assert_eq!((derived.rule_id, derived.effect), (Some(3), Some("pin")));
        assert!(derived.counted);
    }

    #[test]
    fn r2_a_row_at_the_top_of_its_pin_is_current_and_uncounted() {
        let releases = [release("1.0", 10), release("1.1", 20), release("2.0", 30)];
        let rules = [rule(3, pin("1.*"))];
        let mut row = input("1.1", &releases);
        row.rules = &rules;
        let derived = pypi(row);
        assert_eq!(derived.latest.as_deref(), Some("2.0"));
        assert_eq!(derived.drift, Drift::Current);
        assert_eq!(derived.behind_since, None);
        assert!(!derived.counted);
    }

    #[test]
    fn r2_a_pin_without_newer_versions_in_range_keeps_the_row_current() {
        let deb = ecosystem::find("deb").unwrap();
        let rules = [Rule {
            ecosystem: "deb".into(),
            ..rule(3, pin("1.*"))
        }];
        let mut row = input("1.2-1", &[]);
        row.candidate = Some("2.0-1");
        row.rules = &rules;
        let derived = derive(deb, &row);
        assert_eq!(derived.latest.as_deref(), Some("2.0-1"));
        assert_eq!(derived.drift, Drift::Current);
        assert!(!derived.counted);
    }

    #[test]
    fn r1_ignore_keeps_the_drift_but_does_not_count_it() {
        let releases = [release("1.0", 10), release("2.0", 20)];
        let rules = [rule(4, Effect::Ignore { classes: None })];
        let mut row = input("1.0", &releases);
        row.rules = &rules;
        let derived = pypi(row);
        assert_eq!(derived.drift, Drift::Major);
        assert_eq!((derived.rule_id, derived.effect), (Some(4), Some("ignore")));
        assert!(!derived.counted);
    }

    #[test]
    fn r1_ignore_classes_leave_other_classes_counted() {
        let releases = [release("1.0", 10), release("1.1", 20)];
        let rules = [rule(
            4,
            Effect::Ignore {
                classes: Some(vec![Drift::Major]),
            },
        )];
        let mut row = input("1.0", &releases);
        row.rules = &rules;
        let derived = pypi(row);
        assert_eq!((derived.drift, derived.rule_id), (Drift::Minor, None));
        assert!(derived.counted);
    }

    #[test]
    fn r3_a_snooze_hides_drift_until_its_date() {
        let releases = [release("1.0", 10), release("1.1", 20)];
        let rules = [rule(
            5,
            Effect::Snooze {
                until: Some(2000),
                until_latest: None,
            },
        )];
        for (now, counted) in [(1999, false), (2000, true)] {
            let mut row = input("1.0", &releases);
            row.rules = &rules;
            row.now = now;
            let derived = pypi(row);
            assert_eq!(derived.counted, counted, "now = {now}");
            assert_eq!(derived.rule_id.is_some(), !counted, "now = {now}");
        }
    }
}
