use super::pep440::Version;
use super::{Drift, drift_by_position};
use std::cmp::Ordering;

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
