use super::{Drift, drift_by_position};
use semver::Version;
use std::cmp::Ordering;

/// npm tolerates a leading `v` or `=`; everything else semver rejects stays unparsed.
fn parse(text: &str) -> Option<Version> {
    let text = text.trim();
    let text = text.strip_prefix(['v', '=']).unwrap_or(text).trim_start();
    Version::parse(text).ok()
}

pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(parse(a)?.cmp_precedence(&parse(b)?))
}

pub fn classify(installed: &str, latest: &str) -> Drift {
    let (Some(installed), Some(latest)) = (parse(installed), parse(latest)) else {
        return Drift::Unknown;
    };
    if installed.cmp_precedence(&latest) != Ordering::Less {
        return Drift::Current;
    }
    let components = |v: &Version| [v.major, v.minor, v.patch];
    drift_by_position(&components(&installed), &components(&latest))
}

pub fn is_prerelease(version: &str) -> bool {
    parse(version).is_some_and(|v| !v.pre.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecosystem::testing::{drift, ordering, rows};

    #[test]
    fn l5_npm_ordering() {
        for [a, b, want] in rows("npm-compare.csv") {
            assert_eq!(compare(&a, &b), Some(ordering(&want)), "{a} vs {b}");
        }
    }

    #[test]
    fn l5_npm_loose_versions_have_no_ordering() {
        for loose in [
            "", "1", "1.0", "1.2.3.4", "latest", "^1.2.3", "01.2.3", "1.2.x",
        ] {
            assert_eq!(compare(loose, "1.0.0"), None, "{loose:?}");
        }
    }

    #[test]
    fn d1_npm_classification() {
        for [installed, latest, want] in rows("npm-classify.csv") {
            assert_eq!(
                classify(&installed, &latest),
                drift(&want),
                "{installed} -> {latest}"
            );
        }
    }

    #[test]
    fn l2_npm_prerelease_tag_marks_prerelease() {
        assert!(is_prerelease("1.0.0-rc.1"));
        assert!(is_prerelease("v2.0.0-beta"));
        assert!(!is_prerelease("1.0.0+build"));
        assert!(!is_prerelease("1.0"));
    }
}
