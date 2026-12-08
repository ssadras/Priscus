use std::io::{BufRead, BufReader};
use std::path::Path;

use priscus_report::{Channel, Package, Source, SourceKind};

use super::SystemCollector;
use super::apt::{self, AptList};
use super::apt_sources;
use crate::report::rfc3339_utc;
use crate::root::Root;

const STATUS: &str = "/var/lib/dpkg/status";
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
        root.exists(Path::new(STATUS))
    }

    fn collect(&self, root: &Root) -> Result<Source, String> {
        let file = root
            .open(Path::new(STATUS))
            .map_err(|error| format!("opening {STATUS}: {error}"))?;
        let installed = parse_status(BufReader::new(file))
            .map_err(|error| format!("parsing {STATUS} {error}"))?;
        // Without apt the server resolves candidates from the repository index instead.
        let apt_list = apt::list_installed()
            .inspect_err(|error| log!("warn", "no candidates from apt", error = error))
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
            read_from: STATUS.to_owned(),
            channel: Channel {
                repos: apt_sources::read_repos(root),
                lists_updated_at,
                ..Channel::default()
            },
            packages: merge(installed, apt_list.as_ref()),
            error: None,
        })
    }
}

fn merge(installed: Vec<Installed>, apt_list: Option<&AptList>) -> Vec<Package> {
    installed
        .into_iter()
        .map(|package| {
            let entry =
                apt_list.and_then(|list| list.get(&(package.name.clone(), package.arch.clone())));
            Package {
                candidate: entry.map(|entry| {
                    entry
                        .candidate
                        .clone()
                        .unwrap_or_else(|| package.version.clone())
                }),
                repo: entry.and_then(|entry| entry.suite.clone()),
                name: package.name,
                version: package.version,
                arch: Some(package.arch),
                direct: None,
            }
        })
        .collect()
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
    fn into_installed(self) -> Result<Option<Installed>, String> {
        let line = self.first_line;
        let missing = |field: &str| format!("line {line}: missing {field}");
        let package = self.package.ok_or_else(|| missing("Package"))?;
        let status = self.status.ok_or_else(|| missing("Status"))?;
        if status != "install ok installed" && status != "hold ok installed" {
            return Ok(None);
        }
        Ok(Some(Installed {
            name: package,
            version: self.version.ok_or_else(|| missing("Version"))?,
            arch: self.arch.ok_or_else(|| missing("Architecture"))?,
        }))
    }
}

pub fn parse_status(reader: impl BufRead) -> Result<Vec<Installed>, String> {
    let mut installed = Vec::new();
    let mut paragraph = Paragraph::default();
    let mut in_paragraph = false;
    for (index, line) in reader.lines().enumerate() {
        let number = index + 1;
        let line = line.map_err(|error| format!("line {number}: {error}"))?;
        if line.is_empty() {
            if in_paragraph {
                installed.extend(std::mem::take(&mut paragraph).into_installed()?);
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
        installed.extend(paragraph.into_installed()?);
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const STATUS_FIXTURE: &str = include_str!("../../../../testdata/dpkg/trixie.status");
    const APT_FIXTURE: &str = include_str!("../../../../testdata/apt/trixie-installed.txt");

    fn installed_as_json(status: &str) -> Vec<Value> {
        parse_status(status.as_bytes())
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
            parse_status(text.as_bytes()).unwrap_err(),
            "line 6: missing Version"
        );
        assert_eq!(
            parse_status("Package a\n".as_bytes()).unwrap_err(),
            "line 1: not a `Field: value` line"
        );
    }

    #[test]
    fn a_status_file_without_a_final_newline_still_ends_the_last_paragraph() {
        let text = "Package: a\nStatus: install ok installed\nVersion: 1\nArchitecture: all";
        assert_eq!(parse_status(text.as_bytes()).unwrap().len(), 1);
    }

    #[test]
    fn candidates_and_repos_come_from_apt_when_available() {
        let installed = parse_status(STATUS_FIXTURE.as_bytes()).unwrap();
        let packages = merge(installed, Some(&apt::parse_apt_list(APT_FIXTURE)));
        let want: Value = serde_json::from_str(include_str!(
            "../../../../testdata/apt/trixie-packages.expected.json"
        ))
        .unwrap();
        assert_eq!(serde_json::to_value(packages).unwrap(), want);
    }

    #[test]
    fn without_apt_packages_have_no_candidate() {
        let installed = parse_status(STATUS_FIXTURE.as_bytes()).unwrap();
        assert!(
            merge(installed, None)
                .iter()
                .all(|p| p.candidate.is_none() && p.repo.is_none())
        );
    }
}
