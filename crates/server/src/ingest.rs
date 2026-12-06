use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use priscus_report::{ErrorScope, Report, Source, SourceKind};
use rusqlite::{Connection, named_params};

use crate::ecosystem::{deb, npm, pypi};

// Stands in for the ecosystem registry until it lands.
const KNOWN_ECOSYSTEMS: [&str; 6] = ["deb", "apk", "pypi", "npm", "go", "cargo"];

const UNSUPPORTED_ECOSYSTEM: &str = "ecosystem not supported by this server";

#[derive(Debug)]
pub enum IngestError {
    InvalidGeneratedAt(jiff::Error),
    /// The report is not newer than the last accepted one.
    Conflict(String),
    Database(rusqlite::Error),
}

impl From<rusqlite::Error> for IngestError {
    fn from(error: rusqlite::Error) -> Self {
        IngestError::Database(error)
    }
}

#[derive(Debug)]
pub struct IngestOutcome {
    pub host_name: String,
    /// Packages without an `upstream` row, for the resolver.
    pub new_package_ids: Vec<i64>,
    /// The host whose snapshot was replaced, for drift recomputation.
    pub changed_host: i64,
}

#[derive(Clone, Copy)]
enum ChangeKind {
    Added,
    Removed,
    Upgraded,
    Downgraded,
    SourceAdded,
    SourceRemoved,
}

impl ChangeKind {
    fn as_str(self) -> &'static str {
        match self {
            ChangeKind::Added => "added",
            ChangeKind::Removed => "removed",
            ChangeKind::Upgraded => "upgraded",
            ChangeKind::Downgraded => "downgraded",
            ChangeKind::SourceAdded => "source_added",
            ChangeKind::SourceRemoved => "source_removed",
        }
    }
}

struct InstalledRow {
    id: i64,
    candidate: Option<String>,
    repo: Option<String>,
    direct: Option<bool>,
}

/// What happened to one package's versions inside one source.
#[derive(Default)]
struct VersionDelta {
    removed: Vec<String>,
    added: Vec<String>,
    kept: usize,
}

fn kind_name(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::System => "system",
        SourceKind::App => "app",
        SourceKind::Container => "container",
    }
}

fn scope_of(kind_name: &str) -> ErrorScope {
    match kind_name {
        "system" => ErrorScope::System,
        "app" => ErrorScope::Apps,
        "container" => ErrorScope::Containers,
        other => unreachable!("sources.kind is constrained by the schema, got {other}"),
    }
}

pub(crate) fn source_label(container: &str, location: &str, ecosystem: &str) -> String {
    if container.is_empty() {
        format!("{location} ({ecosystem})")
    } else {
        format!("{container}:{location} ({ecosystem})")
    }
}

fn compare_versions(ecosystem: &str, a: &str, b: &str) -> Option<Ordering> {
    match ecosystem {
        "deb" => deb::compare(a, b),
        "pypi" => pypi::compare(a, b),
        "npm" => npm::compare(a, b),
        _ => None,
    }
}

/// Stores the report as the host's current snapshot and records what changed since the last one.
/// Runs inside the caller's write transaction. `kernel_latest` is the last entry of the reported
/// kernel list, not the highest version.
pub fn ingest(
    conn: &Connection,
    host_id: i64,
    report: &Report,
    now: i64,
) -> Result<IngestOutcome, IngestError> {
    let generated_at = report
        .generated_at
        .parse::<jiff::Timestamp>()
        .map_err(IngestError::InvalidGeneratedAt)?
        .as_second();
    let (host_name, previous): (String, Option<i64>) = conn.query_row(
        "SELECT name, report_generated_at FROM hosts WHERE id = :host",
        named_params! { ":host": host_id },
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if previous.is_some_and(|previous| generated_at <= previous) {
        return Err(IngestError::Conflict(format!(
            "report generated at {} is not newer than the last accepted report",
            report.generated_at
        )));
    }

    update_host(conn, host_id, report, generated_at, now)?;
    let mut snapshot = Snapshot {
        conn,
        host_id,
        now,
        package_ids: HashMap::new(),
    };
    let mut seen_source_ids = HashSet::new();
    for source in &report.sources {
        seen_source_ids.insert(snapshot.store_source(source)?);
    }
    snapshot.remove_missing_sources(&seen_source_ids, report)?;

    let mut new_package_ids = Vec::new();
    let mut has_upstream =
        conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM upstream WHERE package_id = :package)")?;
    for &package_id in snapshot.package_ids.values() {
        let known: bool =
            has_upstream.query_row(named_params! { ":package": package_id }, |row| row.get(0))?;
        if !known {
            new_package_ids.push(package_id);
        }
    }
    new_package_ids.sort_unstable();
    Ok(IngestOutcome {
        host_name,
        new_package_ids,
        changed_host: host_id,
    })
}

fn update_host(
    conn: &Connection,
    host_id: i64,
    report: &Report,
    generated_at: i64,
    now: i64,
) -> Result<(), IngestError> {
    let environment_id: i64 = conn.query_row(
        "INSERT INTO environments (name) VALUES (:name)
         ON CONFLICT (name) DO UPDATE SET name = excluded.name
         RETURNING id",
        named_params! { ":name": report.host.environment },
        |row| row.get(0),
    )?;
    let host = &report.host;
    let errors = serde_json::to_string(&report.errors).expect("collector errors serialize");
    conn.execute(
        "UPDATE hosts SET
            environment_id = :environment, last_report_at = :now, report_generated_at = :generated_at,
            hostname = :hostname, arch = :arch, os_id = :os_id, os_version = :os_version, os_name = :os_name,
            kernel_running = :kernel_running, kernel_latest = :kernel_latest, reboot_required = :reboot_required,
            agent_version = :agent_version, report_format = :format, errors = :errors
         WHERE id = :host",
        named_params! {
            ":environment": environment_id,
            ":now": now,
            ":generated_at": generated_at,
            ":hostname": host.hostname,
            ":arch": host.arch,
            ":os_id": host.os.id,
            ":os_version": host.os.version_id,
            ":os_name": host.os.name,
            ":kernel_running": host.kernel.as_ref().map(|kernel| &kernel.running),
            ":kernel_latest": host.kernel.as_ref().and_then(|kernel| kernel.installed.last()),
            ":reboot_required": host.reboot_required,
            ":agent_version": report.agent_version,
            ":format": report.format,
            ":errors": errors,
            ":host": host_id,
        },
    )?;
    Ok(())
}

struct Snapshot<'a> {
    conn: &'a Connection,
    host_id: i64,
    now: i64,
    /// (ecosystem, normalized name) of every package seen in this report, with its id.
    package_ids: HashMap<(String, String), i64>,
}

impl Snapshot<'_> {
    /// Upserts the source and, unless it is broken, replaces its installed rows. Returns its id.
    fn store_source(&mut self, source: &Source) -> Result<i64, IngestError> {
        let kind = kind_name(source.kind);
        let container = source
            .container
            .as_ref()
            .map_or("", |container| &container.name);
        let label = source_label(container, &source.location, &source.ecosystem);
        let error = if KNOWN_ECOSYSTEMS.contains(&source.ecosystem.as_str()) {
            source.error.as_deref()
        } else {
            Some(UNSUPPORTED_ECOSYSTEM)
        };
        let channel = serde_json::to_string(&source.channel).expect("channel serializes");
        let params = named_params! {
            ":host": self.host_id,
            ":kind": kind,
            ":ecosystem": source.ecosystem,
            ":container": container,
            ":location": source.location,
            ":app": source.app,
            ":read_from": source.read_from,
            ":channel": channel,
            ":image": source.container.as_ref().map(|container| &container.image),
            ":error": error,
            ":now": self.now,
        };
        let existing: Option<i64> = self
            .conn
            .prepare_cached(
                "SELECT id FROM sources
                 WHERE host_id = :host AND kind = :kind AND ecosystem = :ecosystem
                   AND container = :container AND location = :location",
            )?
            .query_row(
                named_params! {
                    ":host": self.host_id, ":kind": kind, ":ecosystem": source.ecosystem,
                    ":container": container, ":location": source.location,
                },
                |row| row.get(0),
            )
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;

        let source_id = match existing {
            Some(source_id) => {
                self.conn
                    .prepare_cached(
                        "UPDATE sources SET app = :app, read_from = :read_from, channel = :channel,
                            container_image = :image, error = :error, last_seen_at = :now
                         WHERE host_id = :host AND kind = :kind AND ecosystem = :ecosystem
                           AND container = :container AND location = :location",
                    )?
                    .execute(params)?;
                source_id
            }
            None => {
                self.conn
                    .prepare_cached(
                        "INSERT INTO sources (host_id, kind, ecosystem, container, location, app, read_from,
                                              channel, container_image, error, first_seen_at, last_seen_at)
                         VALUES (:host, :kind, :ecosystem, :container, :location, :app, :read_from,
                                 :channel, :image, :error, :now, :now)",
                    )?
                    .execute(params)?;
                let source_id = self.conn.last_insert_rowid();
                self.record_change(
                    &label,
                    &source.ecosystem,
                    None,
                    ChangeKind::SourceAdded,
                    None,
                    None,
                )?;
                source_id
            }
        };
        if error.is_none() {
            self.diff_installed(source_id, source, &label, existing.is_none())?;
        }
        Ok(source_id)
    }

    fn diff_installed(
        &mut self,
        source_id: i64,
        source: &Source,
        label: &str,
        is_new_source: bool,
    ) -> Result<(), IngestError> {
        let mut existing: HashMap<(i64, String), InstalledRow> = HashMap::new();
        let mut load = self.conn.prepare_cached(
            "SELECT id, package_id, version, candidate, repo, direct FROM installed WHERE source_id = :source",
        )?;
        let mut rows = load.query(named_params! { ":source": source_id })?;
        while let Some(row) = rows.next()? {
            existing.insert(
                (row.get(1)?, row.get(2)?),
                InstalledRow {
                    id: row.get(0)?,
                    candidate: row.get(3)?,
                    repo: row.get(4)?,
                    direct: row.get(5)?,
                },
            );
        }

        let mut wanted = HashMap::new();
        for package in &source.packages {
            let package_id = self.package_id(&source.ecosystem, &package.name)?;
            wanted.insert((package_id, package.version.clone()), package);
        }

        let mut deltas: BTreeMap<i64, VersionDelta> = BTreeMap::new();
        for ((package_id, version), package) in &wanted {
            let delta = deltas.entry(*package_id).or_default();
            match existing.get(&(*package_id, version.clone())) {
                Some(row) => {
                    delta.kept += 1;
                    if row.candidate != package.candidate
                        || row.repo != package.repo
                        || row.direct != package.direct
                    {
                        self.conn
                            .prepare_cached(
                                "UPDATE installed SET candidate = :candidate, repo = :repo, direct = :direct
                                 WHERE id = :id",
                            )?
                            .execute(named_params! {
                                ":candidate": package.candidate,
                                ":repo": package.repo,
                                ":direct": package.direct,
                                ":id": row.id,
                            })?;
                    }
                }
                None => {
                    self.conn
                        .prepare_cached(
                            "INSERT INTO installed (source_id, package_id, version, candidate, repo, direct, first_seen_at)
                             VALUES (:source, :package, :version, :candidate, :repo, :direct, :now)",
                        )?
                        .execute(named_params! {
                            ":source": source_id,
                            ":package": package_id,
                            ":version": version,
                            ":candidate": package.candidate,
                            ":repo": package.repo,
                            ":direct": package.direct,
                            ":now": self.now,
                        })?;
                    delta.added.push(version.clone());
                }
            }
        }
        for ((package_id, version), row) in &existing {
            if wanted.contains_key(&(*package_id, version.clone())) {
                continue;
            }
            self.conn
                .prepare_cached("DELETE FROM installed WHERE id = :id")?
                .execute(named_params! { ":id": row.id })?;
            deltas
                .entry(*package_id)
                .or_default()
                .removed
                .push(version.clone());
        }

        // A first report would otherwise log every package as added; source_added already covers it.
        if is_new_source {
            return Ok(());
        }
        for (package_id, delta) in deltas {
            self.record_version_changes(label, &source.ecosystem, package_id, &delta)?;
        }
        Ok(())
    }

    fn record_version_changes(
        &self,
        label: &str,
        ecosystem: &str,
        package_id: i64,
        delta: &VersionDelta,
    ) -> Result<(), IngestError> {
        let package_id = Some(package_id);
        if let ([from], [to], 0) = (&delta.removed[..], &delta.added[..], delta.kept) {
            let kind = match compare_versions(ecosystem, from, to) {
                Some(Ordering::Greater) => ChangeKind::Downgraded,
                _ => ChangeKind::Upgraded,
            };
            return self.record_change(label, ecosystem, package_id, kind, Some(from), Some(to));
        }
        for version in &delta.removed {
            self.record_change(
                label,
                ecosystem,
                package_id,
                ChangeKind::Removed,
                Some(version),
                None,
            )?;
        }
        for version in &delta.added {
            self.record_change(
                label,
                ecosystem,
                package_id,
                ChangeKind::Added,
                None,
                Some(version),
            )?;
        }
        Ok(())
    }

    /// Deletes the host's sources that this report no longer lists, unless a collector error
    /// for their scope means the collector could not look.
    fn remove_missing_sources(
        &self,
        seen_source_ids: &HashSet<i64>,
        report: &Report,
    ) -> Result<(), IngestError> {
        let mut missing = Vec::new();
        let mut load = self.conn.prepare_cached(
            "SELECT id, kind, ecosystem, container, location FROM sources WHERE host_id = :host",
        )?;
        let mut rows = load.query(named_params! { ":host": self.host_id })?;
        while let Some(row) = rows.next()? {
            let source_id: i64 = row.get(0)?;
            if seen_source_ids.contains(&source_id) {
                continue;
            }
            let kind: String = row.get(1)?;
            if report
                .errors
                .iter()
                .any(|error| error.scope == scope_of(&kind))
            {
                continue;
            }
            let (ecosystem, container, location): (String, String, String) =
                (row.get(2)?, row.get(3)?, row.get(4)?);
            missing.push((
                source_id,
                source_label(&container, &location, &ecosystem),
                ecosystem,
            ));
        }
        for (source_id, label, ecosystem) in missing {
            self.conn
                .prepare_cached("DELETE FROM sources WHERE id = :id")?
                .execute(named_params! { ":id": source_id })?;
            self.record_change(
                &label,
                &ecosystem,
                None,
                ChangeKind::SourceRemoved,
                None,
                None,
            )?;
        }
        Ok(())
    }

    fn package_id(&mut self, ecosystem: &str, name: &str) -> Result<i64, IngestError> {
        let name = if ecosystem == "pypi" {
            pypi::normalize(name)
        } else {
            name.to_owned()
        };
        let key = (ecosystem.to_owned(), name);
        if let Some(&package_id) = self.package_ids.get(&key) {
            return Ok(package_id);
        }
        let package_id = self
            .conn
            .prepare_cached(
                "INSERT INTO packages (ecosystem, name) VALUES (:ecosystem, :name)
                 ON CONFLICT (ecosystem, name) DO UPDATE SET name = excluded.name
                 RETURNING id",
            )?
            .query_row(
                named_params! { ":ecosystem": key.0, ":name": key.1 },
                |row| row.get(0),
            )?;
        self.package_ids.insert(key, package_id);
        Ok(package_id)
    }

    fn record_change(
        &self,
        label: &str,
        ecosystem: &str,
        package_id: Option<i64>,
        kind: ChangeKind,
        from_version: Option<&str>,
        to_version: Option<&str>,
    ) -> Result<(), IngestError> {
        self.conn
            .prepare_cached(
                "INSERT INTO changes (host_id, at, source_label, ecosystem, package_id, kind, from_version, to_version)
                 VALUES (:host, :at, :label, :ecosystem, :package, :kind, :from, :to)",
            )?
            .execute(named_params! {
                ":host": self.host_id,
                ":at": self.now,
                ":label": label,
                ":ecosystem": ecosystem,
                ":package": package_id,
                ":kind": kind.as_str(),
                ":from": from_version,
                ":to": to_version,
            })?;
        Ok(())
    }
}
