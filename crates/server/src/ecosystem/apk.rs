use super::repo_index::{self, APK_FIELDS, IndexSink};
use super::upstream::{BoxFuture, FetchError, Http, IndexFetched, Upstream};
use super::{Drift, Ecosystem, drift_by_position};
use crate::config::RegistryLimit;
use priscus_report::{Channel, Os, Repo};
use std::cmp::Ordering;
use std::collections::HashSet;

pub struct Apk;

impl Ecosystem for Apk {
    fn id(&self) -> &'static str {
        "apk"
    }

    fn label(&self) -> &'static str {
        "Alpine (apk)"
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
        tokenize(version)?;
        Some((0, *numeric_components(version).first()?))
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

fn index_urls(channel: &Channel, arch: &str) -> Vec<String> {
    // The report names architectures the Debian way; apk names these two differently.
    let arch = match arch {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        other => other,
    };
    let fallback;
    let repos = if channel.repos.is_empty() {
        fallback = channel.os.as_ref().map(default_repos).unwrap_or_default();
        &fallback
    } else {
        &channel.repos
    };
    repos
        .iter()
        .filter(|repo| repo_index::is_http(&repo.uri))
        .map(|repo| {
            let uri = repo.uri.trim_end_matches('/');
            format!("{uri}/{arch}/APKINDEX.tar.gz")
        })
        .collect()
}

/// Alpine's own repositories for the release, for images with no repositories file to report.
fn default_repos(os: &Os) -> Vec<Repo> {
    let mut parts = os.version_id.split('.');
    let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
        return Vec::new();
    };
    if os.id != "alpine" {
        return Vec::new();
    }
    ["main", "community"]
        .map(|repo| Repo {
            uri: format!("https://dl-cdn.alpinelinux.org/alpine/v{major}.{minor}/{repo}"),
            suite: None,
            components: Vec::new(),
        })
        .into()
}

fn fetch_index<'a>(
    http: &'a Http,
    url: &'a str,
    etag: Option<&'a str>,
    wanted: &'a HashSet<String>,
) -> BoxFuture<'a, Result<IndexFetched, FetchError>> {
    let sink = IndexSink::new(APK_FIELDS, wanted, compare);
    Box::pin(repo_index::fetch(
        http,
        url,
        etag,
        sink,
        repo_index::unpack_apk,
    ))
}

/// The kinds of token in a version, in apk-tools' own order: when two versions agree up to a
/// point, the one whose next token has the later kind is the smaller (`1.0` < `1.0.1`, `1.0` < `1.0a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// A component after a dot, which is not written with a leading zero.
    DigitOrZero,
    Digit,
    Letter,
    Suffix,
    SuffixNumber,
    /// A commit hash, `~` followed by hex digits.
    Hash,
    RevisionNumber,
    End,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    /// A number is its value, a letter is its byte and a suffix is its rank: `_alpha` to `_rc` are
    /// negative, `_cvs` to `_p` are not.
    value: i64,
    /// The digits or hash as written, which decide the order of dotted components with a leading zero.
    text: &'a str,
}

const PRE_SUFFIXES: [&str; 4] = ["alpha", "beta", "pre", "rc"];
const POST_SUFFIXES: [&str; 5] = ["cvs", "svn", "git", "hg", "p"];

/// `1.2.3[a-z](_suffix[N])*(~hash)?(-rN)?`; `None` for anything else.
fn tokenize(version: &str) -> Option<Vec<Token<'_>>> {
    let number = |kind, rest| {
        let (value, text, rest) = take_number(rest)?;
        Some((Token { kind, value, text }, rest))
    };
    let mut tokens = Vec::new();
    let (token, mut rest) = number(Kind::Digit, version)?;
    tokens.push(token);
    while let Some(tail) = rest.strip_prefix('.') {
        let (token, tail) = number(Kind::DigitOrZero, tail)?;
        tokens.push(token);
        rest = tail;
    }
    if let Some(letter) = rest.bytes().next().filter(u8::is_ascii_lowercase) {
        tokens.push(Token {
            kind: Kind::Letter,
            value: i64::from(letter),
            text: "",
        });
        rest = &rest[1..];
    }
    while let Some(tail) = rest.strip_prefix('_') {
        let (value, tail) = take_suffix(tail)?;
        tokens.push(Token {
            kind: Kind::Suffix,
            value,
            text: "",
        });
        rest = tail;
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            let (token, tail) = number(Kind::SuffixNumber, rest)?;
            tokens.push(token);
            rest = tail;
        }
    }
    if let Some(tail) = rest.strip_prefix('~') {
        let end = tail
            .bytes()
            .position(|b| !b.is_ascii_hexdigit())
            .unwrap_or(tail.len());
        if end == 0 {
            return None;
        }
        tokens.push(Token {
            kind: Kind::Hash,
            value: 0,
            text: &tail[..end],
        });
        rest = &tail[end..];
    }
    if let Some(tail) = rest.strip_prefix("-r") {
        let (token, tail) = number(Kind::RevisionNumber, tail)?;
        tokens.push(token);
        rest = tail;
    }
    rest.is_empty().then_some(tokens)
}

/// A non-empty run of digits: its value, which must fit, and the digits themselves.
fn take_number(text: &str) -> Option<(i64, &str, &str)> {
    let end = text
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(text.len());
    Some((text[..end].parse().ok()?, &text[..end], &text[end..]))
}

fn take_suffix(text: &str) -> Option<(i64, &str)> {
    let pre = PRE_SUFFIXES.iter().enumerate().find_map(|(index, name)| {
        let rank = i64::try_from(index).ok()? - 4;
        Some((rank, text.strip_prefix(name)?))
    });
    pre.or_else(|| {
        POST_SUFFIXES
            .iter()
            .enumerate()
            .find_map(|(index, name)| Some((i64::try_from(index).ok()?, text.strip_prefix(name)?)))
    })
}

fn ordering(a: &[Token], b: &[Token]) -> Ordering {
    // Both lists always have a token at `at`: the loop only advances while their kinds agree.
    for at in 0.. {
        let (token_a, token_b) = (a[at], b[at]);
        // apk reads components with a leading zero as decimal fractions: `1.06` is not 1.6.
        let is_lexical = token_b.kind == Kind::Hash
            || (token_a.kind == Kind::DigitOrZero
                && (token_a.text.starts_with('0') || token_b.text.starts_with('0')));
        let value_order = if is_lexical {
            token_a.text.cmp(token_b.text)
        } else {
            token_a.value.cmp(&token_b.value)
        };
        if value_order != Ordering::Equal {
            return value_order;
        }
        let (next_a, next_b) = (a.get(at + 1), b.get(at + 1));
        let kind = |next: Option<&Token>| next.map_or(Kind::End, |token| token.kind);
        if kind(next_a) == kind(next_b) {
            if next_a.is_none() {
                return Ordering::Equal;
            }
            continue;
        }
        // A pre-release suffix on either side makes that side the smaller one.
        if next_a.is_some_and(|token| token.kind == Kind::Suffix && token.value < 0) {
            return Ordering::Less;
        }
        if next_b.is_some_and(|token| token.kind == Kind::Suffix && token.value < 0) {
            return Ordering::Greater;
        }
        return kind(next_b).cmp(&kind(next_a));
    }
    unreachable!("the loop returns when a version ends")
}

pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(ordering(&tokenize(a)?, &tokenize(b)?))
}

pub fn classify(installed: &str, latest: &str) -> Drift {
    if tokenize(installed).is_none() || tokenize(latest).is_none() {
        return Drift::Unknown;
    }
    if compare(installed, latest) != Some(Ordering::Less) {
        return Drift::Current;
    }
    drift_by_position(&numeric_components(installed), &numeric_components(latest))
}

pub fn is_prerelease(version: &str) -> bool {
    tokenize(version).is_some_and(|tokens| {
        tokens
            .iter()
            .any(|token| token.kind == Kind::Suffix && token.value < 0)
    })
}

/// The dot-separated numbers at the start of a valid version: `1.2.3a_p1-r2` gives `[1, 2, 3]`.
fn numeric_components(version: &str) -> Vec<u64> {
    let end = version
        .bytes()
        .position(|b| !b.is_ascii_digit() && b != b'.')
        .unwrap_or(version.len());
    version[..end]
        .split('.')
        .map(|part| part.parse().expect("a validated version has digits here"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_without_repos_gets_alpines_release_repositories() {
        let os = |id: &str, version_id: &str| Channel {
            os: Some(Os {
                id: id.into(),
                version_id: version_id.into(),
                codename: None,
                name: "Alpine Linux".into(),
            }),
            ..Channel::default()
        };
        assert_eq!(
            index_urls(&os("alpine", "3.21.3"), "amd64"),
            [
                "https://dl-cdn.alpinelinux.org/alpine/v3.21/main/x86_64/APKINDEX.tar.gz",
                "https://dl-cdn.alpinelinux.org/alpine/v3.21/community/x86_64/APKINDEX.tar.gz",
            ]
        );
        assert!(index_urls(&os("wolfi", "20230201"), "amd64").is_empty());
        assert!(index_urls(&os("alpine", "edge"), "amd64").is_empty());
    }
    use crate::ecosystem::testing::{drift, ordering, rows};

    #[test]
    fn l5_apk_ordering() {
        for [a, b, want] in rows("apk-compare.csv") {
            assert_eq!(compare(&a, &b), Some(ordering(&want)), "{a} vs {b}");
        }
    }

    #[test]
    fn l5_apk_invalid_versions_have_no_ordering() {
        let invalid = [
            "",
            "a",
            ".1",
            "1.",
            "1..2",
            "1.0-",
            "1.0-r",
            "1.0-rx",
            "1.0_",
            "1.0_foo",
            "1.0_alpha_",
            "1.0ab",
            "1.A",
            "1.0 ",
            "1:1.0",
            "1.0+git",
            "1.0_p1x",
            "1.0-r1-r2",
            "99999999999999999999",
        ];
        for version in invalid {
            assert_eq!(compare(version, "1.0"), None, "{version:?}");
        }
    }

    #[test]
    fn d1_apk_classification() {
        for [installed, latest, want] in rows("apk-classify.csv") {
            assert_eq!(
                classify(&installed, &latest),
                drift(&want),
                "{installed} -> {latest}"
            );
        }
    }

    #[test]
    fn l2_apk_alpha_beta_pre_and_rc_are_prereleases() {
        for version in [
            "1.0_alpha",
            "1.0_beta2",
            "1.0_pre1-r1",
            "1.0_rc1",
            "1.0_p1_rc1",
        ] {
            assert!(is_prerelease(version), "{version}");
        }
        for version in ["1.0", "1.0_p1", "1.0_git20240101-r2", "1.0-r0", "1.0a", "x"] {
            assert!(!is_prerelease(version), "{version}");
        }
    }

    #[test]
    fn major_is_the_first_component() {
        assert_eq!(Apk.major("3.3.2-r4"), Some((0, 3)));
        assert_eq!(Apk.major("20241121-r1"), Some((0, 20_241_121)));
        assert_eq!(Apk.major("nope"), None);
    }

    // apk-tools' own test vectors (test/unit/version.data) are GPL-2.0, so they are not vendored:
    // APK_VERSION_DATA=/path/to/version.data cargo test -p priscus-server -- --ignored apk_tools
    #[test]
    #[ignore]
    fn l5_apk_matches_apk_tools_version_data() {
        let path = std::env::var("APK_VERSION_DATA").expect("APK_VERSION_DATA is not set");
        let data = std::fs::read_to_string(path).expect("reading version.data");
        let mut failures = Vec::new();
        for line in data.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            match line.split_whitespace().collect::<Vec<_>>()[..] {
                [] => {}
                [version] => match version.strip_prefix('!') {
                    Some(invalid) if compare(invalid, invalid).is_some() => failures.push(line),
                    None if compare(version, version).is_none() => failures.push(line),
                    _ => {}
                },
                [a, op, b] => {
                    let want = match op {
                        "<" => Ordering::Less,
                        ">" => Ordering::Greater,
                        "=" => Ordering::Equal,
                        _ => continue,
                    };
                    // apk sorts invalid versions as strings; we report no ordering for them instead.
                    if let Some(got) = compare(a, b)
                        && got != want
                    {
                        failures.push(line);
                    }
                }
                _ => {}
            }
        }
        assert!(
            failures.is_empty(),
            "{} mismatches:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}
