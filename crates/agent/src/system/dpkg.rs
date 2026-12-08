use std::io::{BufRead, BufReader};
use std::path::Path;

use priscus_report::{Channel, Package, Source, SourceKind};

use super::SystemCollector;
use super::apt::{self, Candidate};
use super::apt_sources;
use crate::host;
use crate::report::rfc3339_utc;
use crate::root::Root;

const STATUS: &str = "/var/lib/dpkg/status";
const STATUS_D: &str = "/var/lib/dpkg/status.d";
const APT_LISTS: &str = "/var/lib/apt/lists";

pub struct Dpkg;

#[derive(Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub arch: String,
}

impl SystemCollector for Dpkg {
    fn ecosystem(&self) -> &'static str {
        "deb"
    }

    fn read_from(&self) -> &'static str {
        STATUS
    }

    fn detect(&self, root: &Root) -> bool {
        root.exists(Path::new(STATUS)) || root.exists(Path::new(STATUS_D))
    }

    fn collect(&self, root: &Root) -> Result<Source, String> {
        let (installed, read_from) = read_installed(root)?;
        // Without lists the server resolves candidates from the repository index instead.
        let candidates = apt::candidates(root, &installed)
            .inspect_err(|error| log!("warn", "no apt candidates", error = error))
            .ok();
        let lists_updated_at = root
            .metadata(Path::new(APT_LISTS))
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(rfc3339_utc);
        Ok(Source {
            kind: SourceKind::System,
            ecosystem: self.ecosystem().to_owned(),
            location: "/".to_owned(),
            app: None,
            container: None,
            read_from: read_from.to_owned(),
            channel: Channel {
                repos: apt_sources::read_repos(root),
                lists_updated_at,
                // Distroless images have no apt sources: the server falls back to the distribution's own.
                os: host::os_release(root).ok(),
                ..Channel::default()
            },
            packages: merge(installed, candidates),
            error: None,
        })
    }
}

// Distroless images have no `status`: each package has its own stanza (without a `Status` field,
// as everything there is installed) in `status.d`, next to `<package>.md5sums` files that are not stanzas.
fn read_installed(root: &Root) -> Result<(Vec<Installed>, &'static str), String> {
    if root.exists(Path::new(STATUS)) {
        let file = root
            .open(Path::new(STATUS))
            .map_err(|error| format!("opening {STATUS}: {error}"))?;
        let installed = parse_status(BufReader::new(file), Stanzas::WithStatus)
            .map_err(|error| format!("parsing {STATUS} {error}"))?;
        return Ok((installed, STATUS));
    }
    let mut names: Vec<_> = root
        .read_dir(Path::new(STATUS_D))
        .map_err(|error| format!("reading {STATUS_D}: {error}"))?
        .into_iter()
        .map(|entry| entry.name.to_string_lossy().into_owned())
        .filter(|name| !name.ends_with(".md5sums"))
        .collect();
    names.sort();
    let mut installed = Vec::new();
    for name in names {
        let path = Path::new(STATUS_D).join(&name);
        let file = root
            .open(&path)
            .map_err(|error| format!("opening {}: {error}", path.display()))?;
        installed.extend(
            parse_status(BufReader::new(file), Stanzas::AlwaysInstalled)
                .map_err(|error| format!("parsing {} {error}", path.display()))?,
        );
    }
    Ok((installed, STATUS_D))
}

fn merge(installed: Vec<Installed>, candidates: Option<Vec<Candidate>>) -> Vec<Package> {
    let mut candidates = candidates.map(Vec::into_iter);
    installed
        .into_iter()
        .map(|package| {
            let candidate = candidates.as_mut().and_then(Iterator::next);
            Package {
                repo: candidate
                    .as_ref()
                    .and_then(|candidate| candidate.suite.clone()),
                candidate: candidate.map(|candidate| candidate.version),
                name: package.name,
                version: package.version,
                arch: Some(package.arch),
                direct: None,
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
pub enum Stanzas {
    WithStatus,
    AlwaysInstalled,
}

#[derive(Default)]
struct Paragraph {
    first_line: usize,
    package: Option<String>,
    status: Option<String>,
    version: Option<String>,
    arch: Option<String>,
}

impl Paragraph {
    // Packages that are removed, half-installed or only have config files left are not installed.
    fn into_installed(self, stanzas: Stanzas) -> Result<Option<Installed>, String> {
        let line = self.first_line;
        let missing = |field: &str| format!("line {line}: missing {field}");
        let package = self.package.ok_or_else(|| missing("Package"))?;
        if let Stanzas::WithStatus = stanzas {
            let status = self.status.ok_or_else(|| missing("Status"))?;
            if status != "install ok installed" && status != "hold ok installed" {
                return Ok(None);
            }
        }
        Ok(Some(Installed {
            name: package,
            version: self.version.ok_or_else(|| missing("Version"))?,
            arch: self.arch.ok_or_else(|| missing("Architecture"))?,
        }))
    }
}

pub fn parse_status(reader: impl BufRead, stanzas: Stanzas) -> Result<Vec<Installed>, String> {
    let mut installed = Vec::new();
    let mut paragraph = Paragraph::default();
    let mut in_paragraph = false;
    for (index, line) in reader.lines().enumerate() {
        let number = index + 1;
        let line = line.map_err(|error| format!("line {number}: {error}"))?;
        if line.is_empty() {
            if in_paragraph {
                installed.extend(std::mem::take(&mut paragraph).into_installed(stanzas)?);
                in_paragraph = false;
            }
            continue;
        }
        if !in_paragraph {
            paragraph.first_line = number;
            in_paragraph = true;
        }
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let (field, value) = line
            .split_once(':')
            .ok_or_else(|| format!("line {number}: not a `Field: value` line"))?;
        let value = value.trim().to_owned();
        match field {
            "Package" => paragraph.package = Some(value),
            "Status" => paragraph.status = Some(value),
            "Version" => paragraph.version = Some(value),
            "Architecture" => paragraph.arch = Some(value),
            _ => {}
        }
    }
    if in_paragraph {
        installed.extend(paragraph.into_installed(stanzas)?);
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const STATUS_FIXTURE: &str = include_str!("../../../../testdata/dpkg/trixie.status");

    fn installed_as_json(status: &str) -> Vec<Value> {
        parse_status(status.as_bytes(), Stanzas::WithStatus)
            .unwrap()
            .iter()
            .map(|p| json!({"name": p.name, "version": p.version, "arch": p.arch}))
            .collect()
    }

    #[test]
    fn keeps_only_installed_and_held_packages() {
        let want: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../testdata/dpkg/trixie.expected.json"
        ))
        .unwrap();
        assert_eq!(installed_as_json(STATUS_FIXTURE), want);
    }

    #[test]
    fn reads_a_real_ubuntu_status_file() {
        let status = include_str!("../../../../testdata/dpkg/ubuntu-24.04.status");
        let want: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../testdata/dpkg/ubuntu-24.04.expected.json"
        ))
        .unwrap();
        assert_eq!(installed_as_json(status), want);
    }

    #[test]
    fn errors_name_the_line_of_the_broken_paragraph() {
        let text = "Package: a\nStatus: install ok installed\nVersion: 1\nArchitecture: all\n\nPackage: b\nStatus: install ok installed\nArchitecture: all\n";
        assert_eq!(
            parse_status(text.as_bytes(), Stanzas::WithStatus).unwrap_err(),
            "line 6: missing Version"
        );
        assert_eq!(
            parse_status("Package a\n".as_bytes(), Stanzas::WithStatus).unwrap_err(),
            "line 1: not a `Field: value` line"
        );
    }

    #[test]
    fn a_status_file_without_a_final_newline_still_ends_the_last_paragraph() {
        let text = "Package: a\nStatus: install ok installed\nVersion: 1\nArchitecture: all";
        assert_eq!(
            parse_status(text.as_bytes(), Stanzas::WithStatus)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn candidates_and_repos_come_from_the_lists_in_the_root() {
        let root = Root::at(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/apt/noble"
        )))
        .unwrap();
        let source = Dpkg.collect(&root).unwrap();
        let want: Value = serde_json::from_str(include_str!(
            "../../../../testdata/apt/noble/packages.expected.json"
        ))
        .unwrap();
        assert_eq!(serde_json::to_value(source.packages).unwrap(), want);
    }

    #[test]
    fn a_distroless_root_is_read_from_status_d_and_reports_its_os() {
        let root = Root::at(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/dpkg/distroless"
        )))
        .unwrap();
        assert!(Dpkg.detect(&root));
        let source = Dpkg.collect(&root).unwrap();
        assert_eq!(source.read_from, "/var/lib/dpkg/status.d");
        let packages: Vec<_> = source
            .packages
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str(), p.candidate.as_deref()))
            .collect();
        assert_eq!(
            packages,
            [
                ("base-files", "12.4+deb12u13", None),
                ("libc6", "2.36-9+deb12u13", None),
                ("libgcc-s1", "12.2.0-14+deb12u1", None),
                ("python3.11-minimal", "3.11.2-6+deb12u6", None),
            ]
        );
        assert!(source.channel.repos.is_empty());
        let os = source.channel.os.unwrap();
        assert_eq!((os.id.as_str(), os.version_id.as_str()), ("debian", "12"));
    }

    #[test]
    fn without_lists_packages_have_no_candidate() {
        let installed = parse_status(STATUS_FIXTURE.as_bytes(), Stanzas::WithStatus).unwrap();
        assert!(
            merge(installed, None)
                .iter()
                .all(|p| p.candidate.is_none() && p.repo.is_none())
        );
    }
}
