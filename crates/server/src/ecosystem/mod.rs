pub mod deb;
pub mod npm;
pub mod pep440;
pub mod pypi;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Drift {
    Current,
    Patch,
    Minor,
    Major,
    Unknown,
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
