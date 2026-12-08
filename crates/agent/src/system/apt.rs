mod packages;
mod preferences;
mod release;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::BufReader;
use std::path::Path;

use self::preferences::Preferences;
use self::release::Release;
use super::debversion;
use super::dpkg::Installed;
use crate::root::Root;

const LISTS: &str = "/var/lib/apt/lists";
const COMPRESSED_SUFFIXES: [&str; 6] = [".lz4", ".gz", ".xz", ".bz2", ".zst", ".lzma"];
const STATUS_PRIORITY: i32 = 100;
const AUTOMATIC_PRIORITY: i32 = 500;
const BUT_AUTOMATIC_UPGRADES_PRIORITY: i32 = 100;
const NOT_AUTOMATIC_PRIORITY: i32 = 1;
// At 1000 and above apt installs a version even when that downgrades.
const DOWNGRADE_PRIORITY: i32 = 1000;

#[derive(Debug, PartialEq)]
pub struct Candidate {
    pub version: String,
    /// The archive (`Suite`) the candidate comes from, or `None` when only dpkg knows the version.
    pub suite: Option<String>,
}

/// One `Packages` file with the repository it belongs to, which is what apt pins match against.
#[derive(Debug)]
struct Index {
    release: Release,
    site: String,
    component: Option<String>,
    arch: Option<String>,
    base_priority: i32,
}

struct Seen {
    version: String,
    index: usize,
}

/// Computes apt's candidate for every installed package from the lists apt downloaded, in the
/// order of `installed`. apt's own cache needs about 80 MB on a real host, so this reads the files
/// itself and keeps only the versions of installed packages. It runs on a `Root`, so containers
/// work the same way.
pub fn candidates(root: &Root, installed: &[Installed]) -> Result<Vec<Candidate>, String> {
    let names = list_names(root)?;
    let mut files: Vec<&String> = names
        .iter()
        .filter(|name| name.ends_with("_Packages"))
        .collect();
    files.sort();
    let compressed = names.iter().filter(|name| is_compressed_list(name)).count();
    if files.is_empty() {
        return Err(format!(
            "no uncompressed *_Packages files in {LISTS} ({compressed} compressed ones are not read)"
        ));
    }
    if compressed > 0 {
        log!("warn", "skipping compressed apt lists", count = compressed);
    }
    let indexes: Vec<Index> = files
        .iter()
        .map(|file| index_of(root, &names, file))
        .collect();

    let wanted: HashMap<(&str, &str), usize> = installed
        .iter()
        .enumerate()
        .map(|(position, package)| ((package.name.as_str(), package.arch.as_str()), position))
        .collect();
    let mut seen: Vec<Vec<Seen>> = installed.iter().map(|_| Vec::new()).collect();
    for (index, file) in files.iter().enumerate() {
        let path = format!("{LISTS}/{file}");
        let scanned = root.open(Path::new(&path)).and_then(|file| {
            packages::for_each(BufReader::new(file), |name, arch, version| {
                if let Some(&position) = wanted.get(&(name, arch)) {
                    seen[position].push(Seen {
                        version: version.to_owned(),
                        index,
                    });
                }
            })
        });
        if let Err(error) = scanned {
            log!(
                "warn",
                "cannot read apt list",
                file = path,
                error = error.to_string()
            );
        }
    }

    let repositories = Repositories {
        indexes,
        status: status_index(),
        preferences: Preferences::load(root),
    };
    Ok(installed
        .iter()
        .zip(&seen)
        .map(|(package, seen)| repositories.choose(package, seen))
        .collect())
}

// apt keeps compressed lists only when `Acquire::GzipIndexes` is set; no decompressor is
// linked into the agent to read them.
fn is_compressed_list(name: &str) -> bool {
    COMPRESSED_SUFFIXES.iter().any(|suffix| {
        name.strip_suffix(suffix)
            .is_some_and(|stem| stem.ends_with("_Packages"))
    })
}

fn list_names(root: &Root) -> Result<Vec<String>, String> {
    let entries = root
        .read_dir(Path::new(LISTS))
        .map_err(|error| format!("reading {LISTS}: {error}"))?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| entry.name.into_string().ok())
        .collect())
}

// A list file is named after its URI with `/` turned into `_`:
// `archive.ubuntu.com_ubuntu_dists_noble-updates_main_binary-amd64_Packages` belongs to the
// release file `archive.ubuntu.com_ubuntu_dists_noble-updates_InRelease`.
fn index_of(root: &Root, names: &[String], file: &str) -> Index {
    let stem = file.strip_suffix("_Packages").unwrap_or(file);
    let site = stem.split('_').next().unwrap_or_default().to_owned();
    let (release, component, arch) = match stem.split_once("_dists_") {
        Some((prefix, rest)) => {
            let (suite_and_component, arch) = rest
                .rsplit_once("_binary-")
                .map_or((rest, None), |(left, arch)| (left, Some(arch.to_owned())));
            // The suite itself may contain `_` (a `/` in the URI), so the split point is the one
            // that names an existing release file.
            let split = suite_and_component
                .match_indices('_')
                .map(|(at, _)| at)
                .find_map(|at| {
                    let release = read_release(
                        root,
                        names,
                        &format!("{prefix}_dists_{}", &suite_and_component[..at]),
                    )?;
                    Some((release, suite_and_component[at + 1..].replace('_', "/")))
                });
            match split {
                Some((release, component)) => (Some(release), Some(component), arch),
                None => (None, None, arch),
            }
        }
        None => (read_release(root, names, stem), None, None),
    };
    let release = release.unwrap_or_else(|| {
        log!("warn", "no Release file for apt list", file = file);
        Release::default()
    });
    let base_priority = match (release.not_automatic, release.but_automatic_upgrades) {
        (false, _) => AUTOMATIC_PRIORITY,
        (true, true) => BUT_AUTOMATIC_UPGRADES_PRIORITY,
        (true, false) => NOT_AUTOMATIC_PRIORITY,
    };
    Index {
        release,
        site,
        component,
        arch,
        base_priority,
    }
}

fn read_release(root: &Root, names: &[String], stem: &str) -> Option<Release> {
    ["InRelease", "Release"].into_iter().find_map(|kind| {
        let name = format!("{stem}_{kind}");
        if !names.contains(&name) {
            return None;
        }
        let parsed = root
            .open(Path::new(&format!("{LISTS}/{name}")))
            .and_then(|file| release::parse(BufReader::new(file)));
        match parsed {
            Ok(release) => Some(release),
            Err(error) => {
                log!(
                    "warn",
                    "cannot read apt release",
                    file = name,
                    error = error.to_string()
                );
                None
            }
        }
    })
}

/// dpkg's status file takes part in the priorities like a list: it carries the installed version.
fn status_index() -> Index {
    Index {
        release: Release {
            suite: Some("now".to_owned()),
            ..Release::default()
        },
        site: String::new(),
        component: None,
        arch: None,
        base_priority: STATUS_PRIORITY,
    }
}

struct Repositories {
    indexes: Vec<Index>,
    status: Index,
    preferences: Preferences,
}

struct Version<'a> {
    version: &'a str,
    files: Vec<&'a Index>,
}

impl Repositories {
    fn choose(&self, package: &Installed, seen: &[Seen]) -> Candidate {
        let mut versions = vec![Version {
            version: &package.version,
            files: Vec::new(),
        }];
        for entry in seen {
            let index = &self.indexes[entry.index];
            match versions.iter_mut().find(|v| v.version == entry.version) {
                Some(known) => known.files.push(index),
                None => versions.push(Version {
                    version: &entry.version,
                    files: vec![index],
                }),
            }
        }
        let priority = |version: &Version| {
            let mut files = version.files.clone();
            if version.version == package.version {
                files.push(&self.status);
            }
            self.preferences
                .priority(&package.name, version.version, &files)
        };
        let best = versions
            .iter()
            .map(|version| (priority(version), version))
            .filter(|(priority, _)| *priority > 0)
            .max_by(|(priority_a, a), (priority_b, b)| {
                priority_a
                    .cmp(priority_b)
                    .then_with(|| debversion::compare(a.version, b.version))
            })
            // Below 1000 apt keeps an installed version that is newer than the best candidate.
            .filter(|(priority, version)| {
                *priority >= DOWNGRADE_PRIORITY
                    || debversion::compare(version.version, &package.version) != Ordering::Less
            });
        let winner = best.map_or(&versions[0], |(_, version)| version);
        // The first file wins a tie, so reverse: `max_by_key` returns the last maximum.
        let suite = winner
            .files
            .iter()
            .rev()
            .max_by_key(|file| {
                self.preferences
                    .priority(&package.name, winner.version, &[file])
            })
            .and_then(|file| file.release.suite.clone());
        Candidate {
            version: winner.version.to_owned(),
            suite,
        }
    }
}

#[cfg(test)]
mod parity;

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;

    fn fixture() -> Root {
        Root::at(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/apt/noble"
        )))
        .unwrap()
    }

    fn installed(name: &str, version: &str, arch: &str) -> Installed {
        Installed {
            name: name.to_owned(),
            version: version.to_owned(),
            arch: arch.to_owned(),
        }
    }

    fn candidate(version: &str, suite: Option<&str>) -> Candidate {
        Candidate {
            version: version.to_owned(),
            suite: suite.map(str::to_owned),
        }
    }

    #[test]
    fn a_newer_installed_version_is_not_downgraded_but_an_older_one_is_upgraded() {
        let got = candidates(
            &fixture(),
            &[
                installed("curl", "9.0.0-1", "amd64"),
                installed("curl", "8.5.0-2ubuntu1", "i386"),
                installed("curl", "8.5.0-2ubuntu1", "amd64"),
            ],
        )
        .unwrap();
        assert_eq!(
            got,
            [
                candidate("9.0.0-1", None),
                candidate("8.5.0-2ubuntu1", None),
                candidate("8.5.0-2ubuntu10.16", Some("noble-updates")),
            ]
        );
    }

    #[test]
    fn candidates_follow_the_release_priorities_and_pins_of_the_fixture() {
        let status = fixture()
            .read_to_string(Path::new("/var/lib/dpkg/status"))
            .unwrap();
        let installed = crate::system::dpkg::parse_status(
            status.as_bytes(),
            crate::system::dpkg::Stanzas::WithStatus,
        )
        .unwrap();
        let got: Vec<Value> = installed
            .iter()
            .zip(candidates(&fixture(), &installed).unwrap())
            .map(|(package, candidate)| {
                json!({"name": package.name, "candidate": candidate.version, "suite": candidate.suite})
            })
            .collect();
        let want: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../testdata/apt/noble/candidates.expected.json"
        ))
        .unwrap();
        assert_eq!(got, want);
    }

    fn lists_dir(name: &str, files: &[&str]) -> (std::path::PathBuf, Root) {
        let base = std::env::temp_dir().join(format!("priscus-apt-{name}-{}", std::process::id()));
        let lists = base.join("var/lib/apt/lists");
        fs::create_dir_all(&lists).unwrap();
        for file in files {
            fs::write(lists.join(file), "").unwrap();
        }
        let root = Root::at(&base).unwrap();
        (base, root)
    }

    #[test]
    fn missing_or_compressed_lists_give_no_candidates() {
        let (base, root) = lists_dir("compressed", &["x_dists_a_main_binary-amd64_Packages.lz4"]);
        let error = candidates(&root, &[]).unwrap_err();
        assert!(error.contains("1 compressed ones are not read"), "{error}");
        // Best effort: a leftover temp directory must not fail the test run.
        fs::remove_dir_all(base).ok();

        let (base, root) = lists_dir("none", &[]);
        fs::remove_dir(base.join("var/lib/apt/lists")).unwrap();
        let error = candidates(&root, &[]).unwrap_err();
        assert!(error.starts_with("reading /var/lib/apt/lists"), "{error}");
        fs::remove_dir_all(base).ok();
    }
}
