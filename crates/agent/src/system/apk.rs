use std::path::Path;

use priscus_report::{Channel, Os, Package, Repo, Source, SourceKind};

use super::SystemCollector;
use crate::host;
use crate::root::Root;

const INSTALLED: &str = "/lib/apk/db/installed";
const REPOSITORIES: &str = "/etc/apk/repositories";
const ALPINE_RELEASE: &str = "/etc/alpine-release";

pub struct Apk;

impl SystemCollector for Apk {
    fn ecosystem(&self) -> &'static str {
        "apk"
    }

    fn read_from(&self) -> &'static str {
        INSTALLED
    }

    fn detect(&self, root: &Root) -> bool {
        root.exists(Path::new(INSTALLED))
    }

    fn collect(&self, root: &Root) -> Result<Source, String> {
        let text = root
            .read_to_string(Path::new(INSTALLED))
            .map_err(|error| format!("reading {INSTALLED}: {error}"))?;
        let packages =
            parse_installed(&text).map_err(|error| format!("parsing {INSTALLED} {error}"))?;
        // A missing repositories file only means the server cannot resolve latest versions.
        let repos = root
            .read_to_string(Path::new(REPOSITORIES))
            .map(|text| parse_repositories(&text))
            .unwrap_or_default();
        Ok(Source {
            kind: SourceKind::System,
            ecosystem: self.ecosystem().to_owned(),
            location: "/".to_owned(),
            app: None,
            container: None,
            read_from: INSTALLED.to_owned(),
            channel: Channel {
                repos,
                os: os(root),
                ..Channel::default()
            },
            packages,
            error: None,
        })
    }
}

fn os(root: &Root) -> Option<Os> {
    let release = root
        .read_to_string(Path::new(ALPINE_RELEASE))
        .ok()
        .map(|text| text.trim().to_owned());
    with_release(host::os_release(root).ok(), release)
}

// `/etc/alpine-release` stands in where os-release is missing or has no VERSION_ID.
fn with_release(os: Option<Os>, release: Option<String>) -> Option<Os> {
    match (os, release) {
        (Some(os), Some(version_id)) if os.version_id.is_empty() => Some(Os { version_id, ..os }),
        (Some(os), _) => Some(os),
        (None, Some(version_id)) => Some(Os {
            id: "alpine".to_owned(),
            name: format!("Alpine Linux {version_id}"),
            version_id,
            codename: None,
        }),
        (None, None) => None,
    }
}

// One URI per line; `@edge https://…` pins packages to a tag, which does not change where the index is.
fn parse_repositories(text: &str) -> Vec<Repo> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let uri = match line.strip_prefix('@') {
                Some(tagged) => tagged
                    .split_once(char::is_whitespace)
                    .map_or("", |(_, uri)| uri),
                None => line,
            };
            Repo {
                uri: uri.trim().to_owned(),
                suite: None,
                components: Vec::new(),
            }
        })
        .filter(|repo| !repo.uri.is_empty())
        .collect()
}

#[derive(Default)]
struct Record {
    first_line: usize,
    name: Option<String>,
    version: Option<String>,
    arch: Option<String>,
}

impl Record {
    fn into_package(self) -> Result<Package, String> {
        let line = self.first_line;
        let missing = |field: &str| format!("line {line}: missing {field}");
        Ok(Package {
            name: self.name.ok_or_else(|| missing("P:"))?,
            version: self.version.ok_or_else(|| missing("V:"))?,
            candidate: None,
            repo: None,
            arch: self.arch,
            direct: None,
        })
    }
}

/// Records are blocks of `K:value` lines separated by blank lines. Only the package name, version
/// and architecture are read; `o:` (the origin package) is not needed until the server resolves
/// sub-packages.
fn parse_installed(text: &str) -> Result<Vec<Package>, String> {
    let mut packages = Vec::new();
    let mut record = Record::default();
    let mut in_record = false;
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if line.is_empty() {
            if in_record {
                packages.push(std::mem::take(&mut record).into_package()?);
                in_record = false;
            }
            continue;
        }
        if !in_record {
            record.first_line = number;
            in_record = true;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("line {number}: not a `K:value` line"))?;
        match key {
            "P" => record.name = Some(value.to_owned()),
            "V" => record.version = Some(value.to_owned()),
            "A" => record.arch = Some(value.to_owned()),
            _ => {}
        }
    }
    if in_record {
        packages.push(record.into_package()?);
    }
    Ok(packages)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn alpine_root() -> Root {
        Root::at(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/apk/alpine-3.21"))
            .unwrap()
    }

    #[test]
    fn reads_an_alpine_3_21_root() {
        let root = alpine_root();
        assert!(Apk.detect(&root));
        let source = Apk.collect(&root).unwrap();
        let want: Value = serde_json::from_str(include_str!(
            "../../../../testdata/apk/alpine-3.21.expected.json"
        ))
        .unwrap();
        assert_eq!(serde_json::to_value(source).unwrap(), want);
    }

    #[test]
    fn errors_name_the_line_of_the_broken_record() {
        let text = "P:a\nV:1.0-r0\nA:x86_64\n\nP:b\nA:x86_64\n";
        assert_eq!(parse_installed(text).unwrap_err(), "line 5: missing V:");
        assert_eq!(
            parse_installed("P a\n").unwrap_err(),
            "line 1: not a `K:value` line"
        );
    }

    #[test]
    fn a_database_without_a_final_blank_line_still_ends_the_last_record() {
        assert_eq!(parse_installed("P:a\nV:1-r0\nA:armv7").unwrap().len(), 1);
    }

    #[test]
    fn repositories_skip_comments_and_lose_their_tags() {
        let text = "# local\n\n  https://a/alpine/v3.21/main\n@edge https://a/alpine/edge/testing\n/media/cdrom/apks\n";
        let uris: Vec<_> = parse_repositories(text)
            .into_iter()
            .map(|r| r.uri)
            .collect();
        assert_eq!(
            uris,
            [
                "https://a/alpine/v3.21/main",
                "https://a/alpine/edge/testing",
                "/media/cdrom/apks"
            ]
        );
    }

    #[test]
    fn the_version_comes_from_alpine_release_when_os_release_lacks_it() {
        let os = Os {
            id: "alpine".to_owned(),
            version_id: String::new(),
            codename: None,
            name: "Alpine Linux".to_owned(),
        };
        let release = || Some("3.20.1".to_owned());
        assert_eq!(
            with_release(Some(os), release()).unwrap().version_id,
            "3.20.1"
        );
        let os = with_release(None, release()).unwrap();
        assert_eq!(
            (os.id.as_str(), os.name.as_str()),
            ("alpine", "Alpine Linux 3.20.1")
        );
        assert_eq!(with_release(None, None), None);
    }
}
