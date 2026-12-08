// The agent must not pull in the server crate, so this is a focused copy of the Debian policy
// ordering in crates/server/src/ecosystem/deb.rs. Both read testdata/versions/deb-compare.csv.
use std::cmp::Ordering;

/// Orders two versions from dpkg or apt, which only hold valid ones.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (epoch_a, upstream_a, revision_a) = split(a);
    let (epoch_b, upstream_b, revision_b) = split(b);
    epoch_a
        .cmp(&epoch_b)
        .then_with(|| compare_part(upstream_a, upstream_b))
        .then_with(|| compare_part(revision_a, revision_b))
}

fn split(version: &str) -> (u64, &str, &str) {
    let (epoch, rest) = match version.split_once(':') {
        Some((epoch, rest)) => (epoch.parse().unwrap_or(0), rest),
        None => (0, version),
    };
    let (upstream, revision) = rest.rsplit_once('-').unwrap_or((rest, ""));
    (epoch, upstream, revision)
}

/// `~` sorts before everything, even the end of the string, letters before other characters,
/// and digit runs compare numerically.
fn compare_part(a: &str, b: &str) -> Ordering {
    fn weight(byte: Option<&u8>) -> i32 {
        match byte {
            None => 0,
            Some(b'~') => -1,
            Some(byte) if byte.is_ascii_digit() => 0,
            Some(byte) if byte.is_ascii_alphabetic() => i32::from(*byte),
            Some(byte) => i32::from(*byte) + 256,
        }
    }
    fn split_digits(text: &[u8]) -> (&[u8], &[u8]) {
        let end = text
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(text.len());
        let (digits, rest) = text.split_at(end);
        let zeros = digits.iter().take_while(|&&byte| byte == b'0').count();
        (&digits[zeros..], rest)
    }
    fn is_non_digit(byte: Option<&u8>) -> bool {
        byte.is_some_and(|byte| !byte.is_ascii_digit())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l5_debian_ordering() {
        let rows = include_str!("../../../../testdata/versions/deb-compare.csv");
        for row in rows.lines().skip(1) {
            let [a, b, want] = row.split(',').collect::<Vec<_>>()[..] else {
                panic!("bad row {row:?}");
            };
            let want = match want {
                "<" => Ordering::Less,
                "=" => Ordering::Equal,
                ">" => Ordering::Greater,
                other => panic!("bad ordering {other:?}"),
            };
            assert_eq!(compare(a, b), want, "{a} vs {b}");
            assert_eq!(compare(b, a), want.reverse(), "{b} vs {a}");
        }
    }
}
