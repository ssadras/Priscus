use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PreKind {
    Alpha,
    Beta,
    ReleaseCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LocalSegment {
    Text(String),
    Number(u64),
}

#[derive(Debug, Clone)]
pub struct Version {
    pub(crate) epoch: u64,
    pub(crate) release: Vec<u64>,
    pub(crate) pre: Option<(PreKind, u64)>,
    pub(crate) post: Option<u64>,
    pub(crate) dev: Option<u64>,
    pub(crate) local: Option<Vec<LocalSegment>>,
}

// Variant order is the sort order: a dev-only release sorts before its pre-releases,
// and a final release after them.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PreRank {
    DevOnly,
    Pre(PreKind, u64),
    Final,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum DevRank {
    Dev(u64),
    Final,
}

impl Version {
    /// Parses and normalizes per PEP 440, including the alternate spellings it allows.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        let text = text.strip_prefix('v').unwrap_or(&text);
        let (public, local) = match text.split_once('+') {
            Some((public, local)) => (public, Some(parse_local(local)?)),
            None => (text, None),
        };
        let (epoch, rest) = match public.split_once('!') {
            Some((epoch, rest)) => (parse_number(epoch)?, rest),
            None => (0, public),
        };

        let (release, rest) = parse_release(rest)?;
        let (pre, rest) = parse_pre(rest);
        let (post, rest) = parse_post(rest);
        let (dev, rest) = parse_dev(rest);
        rest.is_empty().then_some(Self {
            epoch,
            release,
            pre,
            post,
            dev,
            local,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some() || self.dev.is_some()
    }

    fn is_postrelease(&self) -> bool {
        self.post.is_some()
    }

    pub(crate) fn without_local(&self) -> Self {
        Self {
            local: None,
            ..self.clone()
        }
    }

    /// Epoch and release only.
    fn base(&self) -> Self {
        Self {
            epoch: self.epoch,
            release: self.release.clone(),
            pre: None,
            post: None,
            dev: None,
            local: None,
        }
    }

    fn sort_key(&self) -> impl Ord + '_ {
        let trailing_zeros = self.release.iter().rev().take_while(|&&n| n == 0).count();
        let pre = match (self.pre, self.post, self.dev) {
            (None, None, Some(_)) => PreRank::DevOnly,
            (None, ..) => PreRank::Final,
            (Some((kind, number)), ..) => PreRank::Pre(kind, number),
        };
        let dev = self.dev.map_or(DevRank::Final, DevRank::Dev);
        (
            self.epoch,
            &self.release[..self.release.len() - trailing_zeros],
            pre,
            self.post,
            dev,
            self.local.as_deref(),
        )
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

fn parse_number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_local(text: &str) -> Option<Vec<LocalSegment>> {
    text.split(['-', '_', '.'])
        .map(|segment| {
            if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            Some(match parse_number(segment) {
                Some(number) => LocalSegment::Number(number),
                None => LocalSegment::Text(segment.to_owned()),
            })
        })
        .collect()
}

fn leading_digits(text: &str) -> (&str, &str) {
    text.split_at(text.bytes().take_while(u8::is_ascii_digit).count())
}

fn parse_release(text: &str) -> Option<(Vec<u64>, &str)> {
    let (first, mut rest) = leading_digits(text);
    let mut release = vec![parse_number(first)?];
    while let Some(after_dot) = rest.strip_prefix('.') {
        let (digits, after) = leading_digits(after_dot);
        let Some(number) = parse_number(digits) else {
            break;
        };
        release.push(number);
        rest = after;
    }
    Some((release, rest))
}

fn strip_separator(text: &str) -> &str {
    text.strip_prefix(['-', '_', '.']).unwrap_or(text)
}

/// Longest spelling first, so `preview` is not read as `pre` followed by `view`.
fn strip_spelling<'a, T: Copy>(text: &'a str, spellings: &[(&str, T)]) -> Option<(T, &'a str)> {
    spellings
        .iter()
        .find_map(|&(spelling, value)| Some((value, text.strip_prefix(spelling)?)))
}

/// A number after an optional separator; a missing number means zero (`1.0a` is `1.0a0`).
fn parse_implicit_number(text: &str) -> (u64, &str) {
    let (digits, rest) = leading_digits(strip_separator(text));
    match parse_number(digits) {
        Some(number) => (number, rest),
        None => (0, text),
    }
}

fn parse_pre(text: &str) -> (Option<(PreKind, u64)>, &str) {
    const SPELLINGS: [(&str, PreKind); 8] = [
        ("preview", PreKind::ReleaseCandidate),
        ("alpha", PreKind::Alpha),
        ("beta", PreKind::Beta),
        ("pre", PreKind::ReleaseCandidate),
        ("rc", PreKind::ReleaseCandidate),
        ("a", PreKind::Alpha),
        ("b", PreKind::Beta),
        ("c", PreKind::ReleaseCandidate),
    ];
    let Some((kind, rest)) = strip_spelling(strip_separator(text), &SPELLINGS) else {
        return (None, text);
    };
    let (number, rest) = parse_implicit_number(rest);
    (Some((kind, number)), rest)
}

fn parse_post(text: &str) -> (Option<u64>, &str) {
    // The implicit form `1.0-1` means `1.0.post1`.
    if let Some(after_dash) = text.strip_prefix('-') {
        let (digits, rest) = leading_digits(after_dash);
        if let Some(number) = parse_number(digits) {
            return (Some(number), rest);
        }
    }
    let spellings = [("post", ()), ("rev", ()), ("r", ())];
    let Some(((), rest)) = strip_spelling(strip_separator(text), &spellings) else {
        return (None, text);
    };
    let (number, rest) = parse_implicit_number(rest);
    (Some(number), rest)
}

fn parse_dev(text: &str) -> (Option<u64>, &str) {
    let Some(((), rest)) = strip_spelling(strip_separator(text), &[("dev", ())]) else {
        return (None, text);
    };
    let (number, rest) = parse_implicit_number(rest);
    (Some(number), rest)
}

#[derive(Clone, Copy)]
enum Operator {
    Equal,
    NotEqual,
    AtLeast,
    AtMost,
    Greater,
    Less,
    Compatible,
}

struct Clause {
    operator: Operator,
    version: Version,
    /// Only for `==` and `!=`: the version ends in `.*` and matches on epoch and release prefix.
    wildcard: bool,
}

impl Clause {
    fn parse(text: &str) -> Option<Self> {
        // Two-character operators first, so `>=` is not read as `>`.
        const OPERATORS: [(&str, Operator); 7] = [
            ("~=", Operator::Compatible),
            ("==", Operator::Equal),
            ("!=", Operator::NotEqual),
            (">=", Operator::AtLeast),
            ("<=", Operator::AtMost),
            (">", Operator::Greater),
            ("<", Operator::Less),
        ];
        let (operator, rest) = strip_spelling(text.trim(), &OPERATORS)?;
        let rest = rest.trim();
        let (version, wildcard) = match rest.strip_suffix(".*") {
            Some(prefix) => (prefix, true),
            None => (rest, false),
        };
        let version = Version::parse(version)?;
        let is_equality = matches!(operator, Operator::Equal | Operator::NotEqual);
        let is_valid = match (wildcard, is_equality) {
            (true, false) => false,
            (true, true) => {
                version.pre.is_none()
                    && version.post.is_none()
                    && version.dev.is_none()
                    && version.local.is_none()
            }
            (false, true) => true,
            (false, false) => version.local.is_none(),
        };
        let needs_two_components = matches!(operator, Operator::Compatible);
        (is_valid && (!needs_two_components || version.release.len() >= 2)).then_some(Self {
            operator,
            version,
            wildcard,
        })
    }

    fn admits(&self, candidate: &Version) -> bool {
        let spec = &self.version;
        match self.operator {
            Operator::Equal => self.equals(candidate),
            Operator::NotEqual => !self.equals(candidate),
            Operator::AtLeast => candidate.without_local() >= *spec,
            Operator::AtMost => candidate.without_local() <= *spec,
            // `<3` excludes `3.0rc1`, and `>3` excludes `3.0.post1` and `3.0+local`
            // (PEP 440, exclusive ordered comparison).
            Operator::Less => {
                candidate < spec
                    && !(!spec.is_prerelease()
                        && candidate.is_prerelease()
                        && candidate.base() == spec.base())
            }
            Operator::Greater => {
                candidate > spec
                    && !(candidate.base() == spec.base()
                        && ((!spec.is_postrelease() && candidate.is_postrelease())
                            || candidate.local.is_some()))
            }
            Operator::Compatible => {
                let mut prefix = spec.base();
                prefix.release.pop();
                candidate.without_local() >= *spec && has_release_prefix(candidate, &prefix)
            }
        }
    }

    fn equals(&self, candidate: &Version) -> bool {
        if self.wildcard {
            return has_release_prefix(candidate, &self.version);
        }
        // A spec without a local label matches candidates whatever their label.
        if self.version.local.is_none() {
            candidate.without_local() == self.version
        } else {
            *candidate == self.version
        }
    }
}

/// Epoch matches and the release starts with the prefix's release, zero-padded: `3` is in `==3.0.*`.
fn has_release_prefix(candidate: &Version, prefix: &Version) -> bool {
    candidate.epoch == prefix.epoch
        && prefix
            .release
            .iter()
            .enumerate()
            .all(|(i, &n)| candidate.release.get(i).copied().unwrap_or(0) == n)
}

/// Whether a `Requires-Python` style specifier set admits `version`; `None` if the set is
/// malformed or uses an unsupported operator such as `===`. Pre-releases are not filtered out.
pub fn specifiers_admit(spec: &str, version: &Version) -> Option<bool> {
    if spec.trim().is_empty() {
        return Some(true);
    }
    let clauses: Vec<Clause> = spec.split(',').map(Clause::parse).collect::<Option<_>>()?;
    Some(clauses.iter().all(|clause| clause.admits(version)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecosystem::testing::{ordering, rows};

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text:?} should parse"))
    }

    #[test]
    fn l5_pep440_ordering() {
        for [a, b, want] in rows("pypi-compare.csv") {
            assert_eq!(version(&a).cmp(&version(&b)), ordering(&want), "{a} vs {b}");
        }
    }

    #[test]
    fn l5_pep440_rejects_invalid_versions() {
        for invalid in [
            "", "abc", "1.0.", "1..0", "1.0+", "1.0+a..b", "1.0 x", "!1.0", "1.0.*",
        ] {
            assert!(Version::parse(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    fn l3_pep440_specifiers() {
        for [spec, candidate, want] in rows("pep440-specifiers.csv") {
            assert_eq!(
                specifiers_admit(&spec, &version(&candidate)),
                Some(want == "true"),
                "{spec:?} on {candidate}"
            );
        }
    }

    #[test]
    fn l3_pep440_malformed_specifiers_are_unknown() {
        for spec in [
            "python",
            ">=",
            ">=3.8,",
            ",>=3.8",
            "===3.8",
            "~=3",
            ">=3.8.*",
            "==3.8.a.*",
            "3.8",
        ] {
            assert_eq!(specifiers_admit(spec, &version("3.9")), None, "{spec:?}");
        }
    }
}
