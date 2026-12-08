use super::upstream::Upstream;
use super::{Drift, Ecosystem, drift_by_position};
use std::cmp::Ordering;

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
        Upstream::HostCandidate
    }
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
