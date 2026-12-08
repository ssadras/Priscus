use super::upstream::{BoxFuture, FetchError, Fetched, Http, Release, Upstream, unix_seconds};
use super::{Drift, Ecosystem, drift_by_position};
use crate::config::RegistryLimit;
use semver::Version;
use serde::Deserialize;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;

pub struct Npm;

impl Ecosystem for Npm {
    fn id(&self) -> &'static str {
        "npm"
    }

    fn label(&self) -> &'static str {
        "Node.js (npm)"
    }

    fn normalize(&self, name: &str) -> String {
        name.to_owned()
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
        Some((0, parse(version)?.major))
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

/// The few fields of a packument that matter; serde skips the rest of the document.
#[derive(Deserialize)]
struct Packument {
    #[serde(rename = "dist-tags", default)]
    dist_tags: DistTags,
    #[serde(default)]
    time: BTreeMap<String, String>,
    versions: BTreeMap<String, PackageVersion>,
}

#[derive(Deserialize, Default)]
struct DistTags {
    latest: Option<String>,
}

#[derive(Deserialize)]
struct PackageVersion {
    deprecated: Option<Value>,
}

fn fetch<'a>(
    http: &'a Http,
    name: &'a str,
    etag: Option<&'a str>,
) -> BoxFuture<'a, Result<Fetched, FetchError>> {
    Box::pin(async move {
        let url = format!("{}/{}", http.npm_url, name.replace('/', "%2F"));
        http.get_releases(&url, etag, compare, |packument: Packument| {
            let releases = packument
                .versions
                .into_iter()
                .map(|(version, details)| Release {
                    released_at: packument.time.get(&version).and_then(|t| unix_seconds(t)),
                    prerelease: is_prerelease(&version),
                    yanked: false,
                    // An empty message is how npm un-deprecates a version.
                    deprecated: matches!(details.deprecated, Some(Value::String(m)) if !m.is_empty()),
                    requires_python: None,
                    version,
                })
                .collect();
            (releases, packument.dist_tags.latest)
        })
        .await
    })
}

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
