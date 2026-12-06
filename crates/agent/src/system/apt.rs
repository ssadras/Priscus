use std::collections::HashMap;
use std::process::{Command, Stdio};

#[derive(Debug, PartialEq)]
pub struct AptEntry {
    pub suite: Option<String>,
    pub candidate: Option<String>,
}

/// Keyed by (name, architecture): multi-arch hosts list one entry per architecture.
pub type AptList = HashMap<(String, String), AptEntry>;

pub fn list_installed() -> Result<AptList, String> {
    let output = Command::new("apt")
        .args(["list", "--installed"])
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("running apt: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "apt list --installed exited with {}",
            output.status
        ));
    }
    Ok(parse_apt_list(&String::from_utf8_lossy(&output.stdout)))
}

// Lines look like `curl/stable-security,now 7.88.1-10+deb12u8 amd64 [installed,upgradable to: 7.88.1-10+deb12u9]`.
// Anything else, such as the `Listing...` header, is skipped: apt's output is not a stable interface.
pub fn parse_apt_list(text: &str) -> AptList {
    text.lines().filter_map(parse_line).collect()
}

fn parse_line(line: &str) -> Option<((String, String), AptEntry)> {
    let (name, rest) = line.split_once('/')?;
    let mut words = rest.split_whitespace();
    let suites = words.next()?;
    let arch = words.nth(1)?;
    let candidate = rest
        .split_once("upgradable to: ")
        .and_then(|(_, tail)| tail.split(']').next())
        .map(str::to_owned);
    let suite = suites
        .split(',')
        .find(|suite| *suite != "now")
        .map(str::to_owned);
    Some((
        (name.to_owned(), arch.to_owned()),
        AptEntry { suite, candidate },
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn parses_a_real_style_capture() {
        let list = parse_apt_list(include_str!(
            "../../../../testdata/apt/trixie-installed.txt"
        ));
        let mut entries: Vec<_> = list.into_iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let got: Vec<Value> = entries
            .iter()
            .map(|((name, arch), entry)| json!({"name": name, "arch": arch, "suite": entry.suite, "candidate": entry.candidate}))
            .collect();
        let want: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../testdata/apt/trixie-installed.expected.json"
        ))
        .unwrap();
        assert_eq!(got, want);
    }

    #[test]
    fn local_only_packages_have_no_suite() {
        let list = parse_apt_list("Listing...\nfoo/now 1.0 amd64 [installed,local]\n");
        assert_eq!(
            list[&("foo".to_owned(), "amd64".to_owned())],
            AptEntry {
                suite: None,
                candidate: None
            }
        );
    }
}
