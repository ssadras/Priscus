//! Compares `candidates` with `apt-cache policy` on the machine running the tests.
use std::collections::HashMap;
use std::io::BufReader;
use std::path::Path;
use std::process::Command;

use super::candidates;
use crate::root::Root;
use crate::system::dpkg::{Installed, Stanzas, parse_status};

#[derive(Default)]
struct Policy {
    candidate: String,
    /// The suites of each version in the table, except the dpkg status.
    suites: HashMap<String, Vec<String>>,
}

fn native_arch() -> String {
    let output = Command::new("dpkg")
        .arg("--print-architecture")
        .output()
        .expect("running dpkg");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn apt_cache_policy(names: &[String]) -> HashMap<String, Policy> {
    let output = Command::new("apt-cache")
        .arg("policy")
        .args(names)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .output()
        .expect("running apt-cache");
    assert!(output.status.success(), "apt-cache policy failed");
    let mut policies = HashMap::new();
    let (mut name, mut version) = (String::new(), String::new());
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if !line.starts_with(' ') {
            name = line.trim_end_matches(':').to_owned();
            policies.insert(name.clone(), Policy::default());
            continue;
        }
        let policy: &mut Policy = policies.get_mut(&name).unwrap();
        if let ["Candidate:", candidate] = words[..] {
            policy.candidate = candidate.to_owned();
        } else if line.starts_with("     ") && !line.starts_with("      ")
            || line.starts_with(" *** ")
        {
            version = words[usize::from(words[0] == "***")].to_owned();
            policy.suites.entry(version.clone()).or_default();
        } else if line.starts_with("        ") && !words[1].starts_with('/') {
            let suite = words[2].split('/').next().unwrap();
            policy
                .suites
                .get_mut(&version)
                .unwrap()
                .push(suite.to_owned());
        }
    }
    policies
}

/// Needs a host with uncompressed apt lists (`Acquire::GzipIndexes` off) and apt-cache.
#[test]
#[ignore = "reads the real apt state of this machine"]
fn candidates_match_apt_cache_policy_on_this_host() {
    let root = Root::host().unwrap();
    let status = root.open(Path::new("/var/lib/dpkg/status")).unwrap();
    let installed = parse_status(BufReader::new(status), Stanzas::WithStatus).unwrap();
    let computed = candidates(&root, &installed).unwrap();

    let native = native_arch();
    let key = |package: &Installed| {
        if package.arch == native || package.arch == "all" {
            package.name.clone()
        } else {
            format!("{}:{}", package.name, package.arch)
        }
    };
    let policies = apt_cache_policy(&installed.iter().map(key).collect::<Vec<_>>());

    let mut mismatches = Vec::new();
    for (package, candidate) in installed.iter().zip(&computed) {
        let policy = &policies[&key(package)];
        let apt_suites = &policy.suites[&policy.candidate];
        let suite_ok = candidate
            .suite
            .as_ref()
            .map_or(apt_suites.is_empty(), |suite| apt_suites.contains(suite));
        if candidate.version != policy.candidate || !suite_ok {
            mismatches.push(format!(
                "{}: computed {} from {:?}, apt-cache {} from {:?}",
                package.name, candidate.version, candidate.suite, policy.candidate, apt_suites
            ));
        }
    }
    println!(
        "compared {} packages, {} mismatches",
        installed.len(),
        mismatches.len()
    );
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
