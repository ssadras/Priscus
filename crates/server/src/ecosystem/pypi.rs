use super::pep440::Version;
use super::upstream::{BoxFuture, FetchError, Fetched, Http, Release, Upstream, unix_seconds};
use super::{Drift, Ecosystem, drift_by_position};
use crate::config::RegistryLimit;
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::BTreeMap;

pub struct Pypi;

impl Ecosystem for Pypi {
    fn id(&self) -> &'static str {
        "pypi"
    }

    fn label(&self) -> &'static str {
        "Python (PyPI)"
    }

    fn normalize(&self, name: &str) -> String {
        normalize(name)
    }

    fn compare(&self, a: &str, b: &str) -> Option<Ordering> {
        compare(a, b)
    }

    fn is_prerelease(&self, version: &str) -> bool {
        is_prerelease(version)
    }

    fn classify(&self, installed: &str, latest: &str) -> Drift {
        classify(installed, latest)
    }

    fn major(&self, version: &str) -> Option<(u64, u64)> {
        let version = Version::parse(version)?;
        Some((version.epoch, *version.release.first()?))
    }

    fn upstream(&self) -> Upstream {
        Upstream::Registry {
            fetch,
            limit: RegistryLimit {
                rps: 10,
                concurrency: 4,
            },
        }
    }
}

#[derive(Deserialize)]
struct Project {
    releases: BTreeMap<String, Vec<File>>,
}

#[derive(Deserialize)]
struct File {
    upload_time_iso_8601: Option<String>,
    #[serde(default)]
    yanked: bool,
    requires_python: Option<String>,
}

fn fetch<'a>(
    http: &'a Http,
    name: &'a str,
    etag: Option<&'a str>,
) -> BoxFuture<'a, Result<Fetched, FetchError>> {
    Box::pin(async move {
        let url = format!("{}/pypi/{name}/json", http.pypi_url);
        http.get_releases(&url, etag, compare, |project: Project| {
            let releases = project
                .releases
                .into_iter()
                // A version without files was deleted; nothing can be installed from it.
                .filter(|(_, files)| !files.is_empty())
                .map(|(version, files)| Release {
                    released_at: files
                        .iter()
                        .filter_map(|file| unix_seconds(file.upload_time_iso_8601.as_deref()?))
                        .min(),
                    prerelease: is_prerelease(&version),
                    yanked: files.iter().all(|file| file.yanked),
                    deprecated: false,
                    requires_python: files.into_iter().find_map(|file| file.requires_python),
                    version,
                })
                .collect();
            (releases, None)
        })
        .await
    })
}

/// PEP 503 name normalization.
pub fn normalize(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut in_separator_run = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !in_separator_run {
                normalized.push('-');
            }
            in_separator_run = true;
        } else {
            normalized.extend(c.to_lowercase());
            in_separator_run = false;
        }
    }
    normalized
}

pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(Version::parse(a)?.cmp(&Version::parse(b)?))
}

pub fn classify(installed: &str, latest: &str) -> Drift {
    let (Some(installed), Some(latest)) = (Version::parse(installed), Version::parse(latest))
    else {
        return Drift::Unknown;
    };
    // A local label (`1.0+distro1`) says who built it, not how far behind it is.
    let (installed, latest) = (installed.without_local(), latest.without_local());
    if installed >= latest {
        return Drift::Current;
    }
    if installed.epoch != latest.epoch {
        return Drift::Major;
    }
    drift_by_position(&installed.release, &latest.release)
}

pub fn is_prerelease(version: &str) -> bool {
    Version::parse(version).is_some_and(|v| v.is_prerelease())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecosystem::testing::{drift, ordering, rows};

    #[test]
    fn l5_pypi_ordering() {
        for [a, b, want] in rows("pypi-compare.csv") {
            assert_eq!(compare(&a, &b), Some(ordering(&want)), "{a} vs {b}");
        }
    }

    #[test]
    fn l5_pypi_invalid_versions_have_no_ordering() {
        assert_eq!(compare("1.0", "not-a-version"), None);
        assert_eq!(compare("", "1.0"), None);
    }

    #[test]
    fn d1_pypi_classification() {
        for [installed, latest, want] in rows("pypi-classify.csv") {
            assert_eq!(
                classify(&installed, &latest),
                drift(&want),
                "{installed} -> {latest}"
            );
        }
    }

    #[test]
    fn l2_pypi_pre_and_dev_releases_are_prereleases() {
        for version in ["1.0a1", "1.0.dev0", "1.0rc1.post1", "2.0b2"] {
            assert!(is_prerelease(version), "{version}");
        }
        for version in ["1.0", "1.0.post1", "1.0+local", "nonsense"] {
            assert!(!is_prerelease(version), "{version}");
        }
    }

    #[test]
    fn l1_pypi_names_normalize_per_pep_503() {
        assert_eq!(normalize("Django"), "django");
        assert_eq!(normalize("zope.interface"), "zope-interface");
        assert_eq!(normalize("Foo_-.Bar"), "foo-bar");
        assert_eq!(normalize("ruamel.yaml.clib"), "ruamel-yaml-clib");
    }
}
