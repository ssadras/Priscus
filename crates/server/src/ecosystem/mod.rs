pub mod apk;
pub mod deb;
pub mod npm;
mod outbound;
pub mod pep440;
pub mod pypi;
mod repo_index;
pub mod upstream;

use std::cmp::Ordering;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use upstream::Upstream;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum Drift {
    Current,
    Patch,
    Minor,
    Major,
    Unknown,
}

impl Drift {
    pub fn as_str(self) -> &'static str {
        match self {
            Drift::Current => "current",
            Drift::Patch => "patch",
            Drift::Minor => "minor",
            Drift::Major => "major",
            Drift::Unknown => "unknown",
        }
    }
}

impl FromSql for Drift {
    fn column_result(value: ValueRef) -> FromSqlResult<Drift> {
        Ok(match value.as_str()? {
            "current" => Drift::Current,
            "patch" => Drift::Patch,
            "minor" => Drift::Minor,
            "major" => Drift::Major,
            "unknown" => Drift::Unknown,
            other => {
                return Err(FromSqlError::Other(
                    format!("unknown drift {other:?}").into(),
                ));
            }
        })
    }
}

/// Everything the server knows about one ecosystem. Adding an ecosystem is one module with
/// an implementation of this trait and one line in `ECOSYSTEMS`.
pub trait Ecosystem: Send + Sync {
    fn id(&self) -> &'static str;
    /// Name shown in the dashboard's ecosystem filter.
    fn label(&self) -> &'static str;
    fn normalize(&self, name: &str) -> String;
    /// `None` when either version cannot be parsed.
    fn compare(&self, a: &str, b: &str) -> Option<Ordering>;
    fn is_prerelease(&self, version: &str) -> bool;
    fn classify(&self, installed: &str, latest: &str) -> Drift;
    /// Epoch and first release component: versions with the same pair share a major.
    fn major(&self, version: &str) -> Option<(u64, u64)>;
    fn upstream(&self) -> Upstream;

    /// Whether the leading numeric components of `version` start with `prefix`, which is how a
    /// pin range like `3.1.*` reads. An epoch is not a component. An ecosystem whose versions
    /// don't start with dotted numbers overrides this.
    fn in_range(&self, version: &str, prefix: &[u64]) -> bool {
        leading_components(version).starts_with(prefix)
    }
}

static ECOSYSTEMS: [&dyn Ecosystem; 4] = [&deb::Deb, &apk::Apk, &pypi::Pypi, &npm::Npm];

pub fn ecosystems() -> &'static [&'static dyn Ecosystem] {
    &ECOSYSTEMS
}

pub fn find(id: &str) -> Option<&'static dyn Ecosystem> {
    ecosystems().iter().copied().find(|e| e.id() == id)
}

/// The dotted numbers a version starts with, after any `1:` or `1!` epoch: `2:3.1.4-5` is `[3, 1, 4]`.
fn leading_components(version: &str) -> Vec<u64> {
    let release = version
        .split_once([':', '!'])
        .map_or(version, |(_, rest)| rest);
    let end = release
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(release.len());
    release[..end]
        .split('.')
        .map_while(|part| part.parse().ok())
        .collect()
}

/// Drift of the first differing component: index 0 is major, 1 minor, anything later patch.
/// Missing components count as zero; equal components mean the difference is only in a suffix.
fn drift_by_position(installed: &[u64], latest: &[u64]) -> Drift {
    let width = installed.len().max(latest.len());
    let component = |parts: &[u64], i: usize| parts.get(i).copied().unwrap_or(0);
    match (0..width).find(|&i| component(installed, i) != component(latest, i)) {
        Some(0) => Drift::Major,
        Some(1) => Drift::Minor,
        _ => Drift::Patch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_components_stop_at_the_first_non_numeric_part() {
        for (version, want) in [
            ("3.1.4", vec![3, 1, 4]),
            ("2:3.1.4-5", vec![3, 1, 4]),
            ("1!2.0rc1", vec![2, 0]),
            ("1.2.3+dfsg-1", vec![1, 2, 3]),
            ("1.2.", vec![1, 2]),
            ("v1.2", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(leading_components(version), want, "{version:?}");
        }
    }

    #[test]
    fn in_range_matches_whole_components() {
        let pypi = find("pypi").unwrap();
        for (version, prefix, want) in [
            ("3.1.2", &[3][..], true),
            ("3.1.2", &[3, 1], true),
            ("3.10.0", &[3, 1], false),
            ("3", &[3, 1], false),
            ("4.0", &[3], false),
        ] {
            assert_eq!(
                pypi.in_range(version, prefix),
                want,
                "{version} in {prefix:?}"
            );
        }
    }
}

#[cfg(test)]
mod testing {
    use super::Drift;
    use std::cmp::Ordering;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/versions/");

    /// Rows of a CSV vector file without its header. Fields may be double-quoted to contain commas.
    pub fn rows<const N: usize>(file: &str) -> Vec<[String; N]> {
        let text = std::fs::read_to_string(format!("{DIR}{file}")).expect("reading vector file");
        text.lines()
            .skip(1)
            .filter(|line| !line.is_empty())
            .map(|line| {
                let fields = split_fields(line);
                <[String; N]>::try_from(fields)
                    .unwrap_or_else(|fields| panic!("{file}: want {N} fields, got {fields:?}"))
            })
            .collect()
    }

    fn split_fields(line: &str) -> Vec<String> {
        let mut fields = vec![String::new()];
        let mut quoted = false;
        for c in line.chars() {
            match c {
                '"' => quoted = !quoted,
                ',' if !quoted => fields.push(String::new()),
                _ => fields.last_mut().expect("starts non-empty").push(c),
            }
        }
        fields
    }

    pub fn ordering(symbol: &str) -> Ordering {
        match symbol {
            "<" => Ordering::Less,
            "=" => Ordering::Equal,
            ">" => Ordering::Greater,
            _ => panic!("unknown ordering {symbol:?}"),
        }
    }

    pub fn drift(name: &str) -> Drift {
        match name {
            "current" => Drift::Current,
            "patch" => Drift::Patch,
            "minor" => Drift::Minor,
            "major" => Drift::Major,
            "unknown" => Drift::Unknown,
            _ => panic!("unknown drift {name:?}"),
        }
    }
}
