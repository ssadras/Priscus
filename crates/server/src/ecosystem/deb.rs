use super::repo_index::{self, DEB_FIELDS, IndexSink, Unpack};
use super::upstream::{
    Answer, BoxFuture, FetchError, Http, IndexFetched, REQUEST_TIMEOUT, Upstream, read_body,
};
use super::{Drift, Ecosystem, drift_by_position};
use crate::config::RegistryLimit;
use priscus_report::{Channel, Os, Repo};
use std::cmp::Ordering;
use std::collections::HashSet;

const MAX_RELEASE_BYTES: usize = 16 << 20;

pub struct Deb;

impl Ecosystem for Deb {
    fn id(&self) -> &'static str {
        "deb"
    }

    fn label(&self) -> &'static str {
        "Debian and Ubuntu"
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
        let version = Version::parse(version)?;
        let first = *numeric_components(version.upstream).first()?;
        Some((version.epoch, first))
    }

    fn upstream(&self) -> Upstream {
        Upstream::RepoIndex {
            index_urls,
            fetch_index,
            limit: RegistryLimit {
                rps: 2,
                concurrency: 2,
            },
        }
    }
}

/// One URL per component of each repository. The part after `#` says which index of the
/// suite's `InRelease` the URL stands for; it is never sent. Flat repositories have no
/// components and are left out.
fn index_urls(channel: &Channel, arch: &str) -> Vec<String> {
    let fallback;
    let repos = if channel.repos.is_empty() {
        fallback = channel.os.as_ref().map(default_repos).unwrap_or_default();
        &fallback
    } else {
        &channel.repos
    };
    let mut urls = Vec::new();
    for repo in repos.iter().filter(|repo| repo_index::is_http(&repo.uri)) {
        let Some(suite) = &repo.suite else { continue };
        let uri = repo.uri.trim_end_matches('/');
        for component in &repo.components {
            urls.push(format!(
                "{uri}/dists/{suite}/InRelease#{component}/binary-{arch}"
            ));
        }
    }
    urls
}

/// The archives a distribution installs from, for images with no apt configuration to report
/// (distroless). Only the release is read from the OS, never its display name.
fn default_repos(os: &Os) -> Vec<Repo> {
    let release = os.version_id.as_str();
    let (archives, codename): (&[(&str, &str, &str)], _) = match os.id.as_str() {
        "debian" => {
            let codename = match release.split('.').next() {
                Some("11") => "bullseye",
                Some("12") => "bookworm",
                Some("13") => "trixie",
                Some("14") => "forky",
                _ => return Vec::new(),
            };
            (
                &[
                    ("https://deb.debian.org/debian", "", "main"),
                    ("https://deb.debian.org/debian", "-updates", "main"),
                    (
                        "https://deb.debian.org/debian-security",
                        "-security",
                        "main",
                    ),
                ],
                codename,
            )
        }
        "ubuntu" => {
            let codename = match release {
                "20.04" => "focal",
                "22.04" => "jammy",
                "24.04" => "noble",
                "25.04" => "plucky",
                "25.10" => "questing",
                _ => return Vec::new(),
            };
            (
                &[
                    ("https://archive.ubuntu.com/ubuntu", "", "main universe"),
                    (
                        "https://archive.ubuntu.com/ubuntu",
                        "-updates",
                        "main universe",
                    ),
                    (
                        "https://security.ubuntu.com/ubuntu",
                        "-security",
                        "main universe",
                    ),
                ],
                codename,
            )
        }
        _ => return Vec::new(),
    };
    archives
        .iter()
        .map(|(uri, pocket, components)| Repo {
            uri: (*uri).to_owned(),
            suite: Some(format!("{codename}{pocket}")),
            components: components.split(' ').map(str::to_owned).collect(),
        })
        .collect()
}

fn fetch_index<'a>(
    http: &'a Http,
    url: &'a str,
    etag: Option<&'a str>,
    wanted: &'a HashSet<String>,
) -> BoxFuture<'a, Result<IndexFetched, FetchError>> {
    Box::pin(fetch_packages(http, url, etag, wanted))
}

async fn fetch_packages(
    http: &Http,
    url: &str,
    etag: Option<&str>,
    wanted: &HashSet<String>,
) -> Result<IndexFetched, FetchError> {
    let (release_url, directory) = url
        .split_once('#')
        .expect("deb index URLs are built with a fragment");
    let Some(release) = fetch_release(http, release_url).await? else {
        return Ok(IndexFetched::NotFound);
    };
    // gzip first: its window is 32 KiB where xz needs megabytes, and Debian and Ubuntu publish both.
    let formats: [(&str, Unpack); 2] = [
        ("Packages.gz", repo_index::unpack_gzip),
        ("Packages.xz", repo_index::unpack_xz),
    ];
    let listed = formats
        .into_iter()
        .find(|(file, _)| lists(&release, &format!("{directory}/{file}")));
    let Some((file, unpack)) = listed else {
        return Ok(IndexFetched::NotFound);
    };
    let suite_url = release_url
        .rsplit_once('/')
        .map_or("", |(suite_url, _)| suite_url);
    let sink = IndexSink::new(DEB_FIELDS, wanted, compare);
    repo_index::fetch(
        http,
        &format!("{suite_url}/{directory}/{file}"),
        etag,
        sink,
        unpack,
    )
    .await
}

/// The suite's `InRelease`, or its `Release` where there is no signed copy. The signature is not
/// checked: index versions only feed drift and are fetched over the mirror's own transport.
async fn fetch_release(http: &Http, in_release_url: &str) -> Result<Option<String>, FetchError> {
    let release_url = in_release_url.replace("/InRelease", "/Release");
    for url in [in_release_url, &release_url] {
        if let Answer::Body(response) = http.get(url, None, REQUEST_TIMEOUT).await? {
            let body = read_body(response, url, MAX_RELEASE_BYTES).await?;
            return Ok(Some(String::from_utf8_lossy(&body).into_owned()));
        }
    }
    Ok(None)
}

/// Whether the hash lists of a `Release` file name `path`: lines of ` <hash> <size> <path>`.
fn lists(release: &str, path: &str) -> bool {
    release
        .lines()
        .any(|line| line.starts_with(' ') && line.split_whitespace().nth(2) == Some(path))
}

struct Version<'a> {
    epoch: u64,
    upstream: &'a str,
    revision: &'a str,
}

impl<'a> Version<'a> {
    fn parse(version: &'a str) -> Option<Self> {
        let (epoch, rest) = match version.split_once(':') {
            Some((epoch, rest)) => (epoch.parse().ok().filter(|_| is_digits(epoch))?, rest),
            None => (0, version),
        };
        let (upstream, revision) = match rest.rsplit_once('-') {
            Some((upstream, revision)) => (upstream, revision),
            None => (rest, ""),
        };
        let has_empty_revision = rest.ends_with('-');
        let is_valid = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-~:".contains(&b))
        };
        (!upstream.is_empty() && !has_empty_revision && is_valid(upstream) && is_valid(revision))
            .then_some(Self {
                epoch,
                upstream,
                revision,
            })
    }

    fn ordering(&self, other: &Self) -> Ordering {
        self.epoch
            .cmp(&other.epoch)
            .then_with(|| compare_part(self.upstream, other.upstream))
            .then_with(|| compare_part(self.revision, other.revision))
    }
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Debian policy ordering of one part: `~` sorts before everything, even the end of the string,
/// letters before other characters, and digit runs compare numerically.
fn compare_part(a: &str, b: &str) -> Ordering {
    fn weight(byte: Option<&u8>) -> i32 {
        match byte {
            None => 0,
            Some(b'~') => -1,
            Some(b) if b.is_ascii_digit() => 0,
            Some(b) if b.is_ascii_alphabetic() => i32::from(*b),
            Some(b) => i32::from(*b) + 256,
        }
    }
    fn split_digits(s: &[u8]) -> (&[u8], &[u8]) {
        let end = s
            .iter()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(s.len());
        let (digits, rest) = s.split_at(end);
        let zeros = digits.iter().take_while(|&&b| b == b'0').count();
        (&digits[zeros..], rest)
    }
    fn is_non_digit(byte: Option<&u8>) -> bool {
        byte.is_some_and(|b| !b.is_ascii_digit())
    }

    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while !a.is_empty() || !b.is_empty() {
        while is_non_digit(a.first()) || is_non_digit(b.first()) {
            let order = weight(a.first()).cmp(&weight(b.first()));
            if order != Ordering::Equal {
                return order;
            }
            // Equal weight of two non-digits means the same byte on both sides.
            (a, b) = (&a[1..], &b[1..]);
        }
        let (digits_a, rest_a) = split_digits(a);
        let (digits_b, rest_b) = split_digits(b);
        let order = digits_a
            .len()
            .cmp(&digits_b.len())
            .then_with(|| digits_a.cmp(digits_b));
        if order != Ordering::Equal {
            return order;
        }
        (a, b) = (rest_a, rest_b);
    }
    Ordering::Equal
}

pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(Version::parse(a)?.ordering(&Version::parse(b)?))
}

pub fn classify(installed: &str, latest: &str) -> Drift {
    let (Some(installed), Some(latest)) = (Version::parse(installed), Version::parse(latest))
    else {
        return Drift::Unknown;
    };
    if installed.ordering(&latest) != Ordering::Less {
        return Drift::Current;
    }
    if installed.epoch != latest.epoch {
        return Drift::Major;
    }
    let (installed, latest) = (
        numeric_components(installed.upstream),
        numeric_components(latest.upstream),
    );
    if installed.is_empty() || latest.is_empty() {
        return Drift::Minor;
    }
    drift_by_position(&installed, &latest)
}

pub fn is_prerelease(version: &str) -> bool {
    Version::parse(version).is_some_and(|v| v.upstream.contains('~'))
}

/// The leading dot-separated numbers of an upstream version: `1.2.3+dfsg` gives `[1, 2, 3]`.
fn numeric_components(upstream: &str) -> Vec<u64> {
    let mut components = Vec::new();
    for part in upstream.split('.') {
        let digits = part.bytes().take_while(u8::is_ascii_digit).count();
        match part[..digits].parse() {
            Ok(number) => components.push(number),
            Err(_) => break,
        }
        if digits < part.len() {
            break;
        }
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(id: &str, version_id: &str) -> Channel {
        Channel {
            os: Some(Os {
                id: id.into(),
                version_id: version_id.into(),
                codename: None,
                name: "Distroless".into(),
            }),
            ..Channel::default()
        }
    }

    #[test]
    fn a_source_without_repos_gets_its_distributions_archives() {
        let urls = index_urls(&channel("debian", "12"), "amd64");
        assert_eq!(
            urls,
            [
                "https://deb.debian.org/debian/dists/bookworm/InRelease#main/binary-amd64",
                "https://deb.debian.org/debian/dists/bookworm-updates/InRelease#main/binary-amd64",
                "https://deb.debian.org/debian-security/dists/bookworm-security/InRelease#main/binary-amd64",
            ]
        );
        let ubuntu = index_urls(&channel("ubuntu", "24.04"), "arm64");
        assert_eq!(ubuntu.len(), 6, "three pockets of main and universe");
        assert!(ubuntu[0].contains("/dists/noble/InRelease#main/binary-arm64"));
    }

    #[test]
    fn an_unknown_distribution_or_release_has_no_indexes() {
        for (id, version_id) in [("debian", "99"), ("devuan", "5"), ("ubuntu", "24.4")] {
            assert!(
                index_urls(&channel(id, version_id), "amd64").is_empty(),
                "{id} {version_id}"
            );
        }
    }
    use crate::ecosystem::testing::{drift, ordering, rows};

    #[test]
    fn l5_deb_ordering() {
        for [a, b, want] in rows("deb-compare.csv") {
            assert_eq!(compare(&a, &b), Some(ordering(&want)), "{a} vs {b}");
        }
    }

    #[test]
    fn l5_deb_invalid_versions_have_no_ordering() {
        for invalid in ["", "x:1.0", ":1.0", "1:", "-1", "1.0-", "1.0 2", "-1:1.0"] {
            assert_eq!(compare(invalid, "1.0"), None, "{invalid:?}");
        }
    }

    #[test]
    fn d1_deb_classification() {
        for [installed, latest, want] in rows("deb-classify.csv") {
            assert_eq!(
                classify(&installed, &latest),
                drift(&want),
                "{installed} -> {latest}"
            );
        }
    }

    #[test]
    fn l2_deb_tilde_upstream_is_prerelease() {
        assert!(is_prerelease("1.0~rc1-1"));
        assert!(is_prerelease("2:1.0~beta"));
        assert!(!is_prerelease("1.0-1~bpo12+1"));
        assert!(!is_prerelease("1.0+dfsg-1"));
        assert!(!is_prerelease(""));
    }
}
