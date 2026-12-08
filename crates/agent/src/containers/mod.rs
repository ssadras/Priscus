mod runtime;

use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use priscus_report::{CollectorError, Container, ErrorScope, Source, SourceKind};

use crate::apps::{self, AppCandidate, discover};
use crate::config::Containers;
use crate::root::Root;
use crate::system;
use runtime::RunningContainer;

const CAP_DAC_READ_SEARCH: u32 = 2;
const CAP_SYS_PTRACE: u32 = 19;
const DEFAULT_SOCKETS: [&str; 3] = [
    "/run/docker.sock",
    "/var/run/docker.sock",
    "/run/podman/podman.sock",
];
const RUN_USER: &str = "/run/user";
const MAX_LISTED_PROBLEMS: usize = 3;

/// What `check` shows: what a run would scan, and what stops it from scanning more.
pub struct Findings {
    pub scanned: Vec<String>,
    pub missing: Vec<String>,
}

struct Found {
    runtime: &'static str,
    container: RunningContainer,
}

struct Discovery {
    found: Vec<Found>,
    problems: Vec<String>,
}

/// Every running container with its OS packages and apps. Containers that cannot be read, and
/// sockets that cannot be reached, become one collector-level error: the run still succeeds.
pub fn collect(config: &Containers) -> (Vec<Source>, Option<CollectorError>) {
    if !config.enabled {
        return (Vec::new(), None);
    }
    let Discovery {
        found,
        mut problems,
    } = discover(config);
    let mut sources = Vec::new();
    for Found { runtime, container } in &found {
        match read_container(container) {
            Ok((root, candidates)) => {
                sources.extend(collect_in(
                    &root,
                    &container_meta(runtime, container),
                    &candidates,
                ));
            }
            Err(problem) => problems.push(problem),
        }
    }
    (sources, collector_error(&problems))
}

pub fn check(config: &Containers) -> Findings {
    let mut findings = Findings {
        scanned: Vec::new(),
        missing: Vec::new(),
    };
    if !config.enabled {
        findings.scanned.push("containers are disabled".to_owned());
        return findings;
    }
    let Discovery { found, problems } = discover(config);
    if found.is_empty() && problems.is_empty() {
        findings
            .scanned
            .push("no container runtime socket found".to_owned());
    }
    findings.missing.extend(problems);
    for Found { runtime, container } in &found {
        findings.scanned.push(format!(
            "container {} ({runtime}, image {}, pid {})",
            container.name, container.image, container.pid
        ));
        if let Err(problem) = read_container(container) {
            findings.missing.push(problem);
        }
    }
    let capabilities = effective_capabilities();
    for (bit, name, why) in [
        (
            CAP_SYS_PTRACE,
            "CAP_SYS_PTRACE",
            "reading /proc/<pid>/root of containers",
        ),
        (
            CAP_DAC_READ_SEARCH,
            "CAP_DAC_READ_SEARCH",
            "reading files owned by other users",
        ),
    ] {
        if capabilities & (1 << bit) == 0 {
            findings
                .missing
                .push(format!("not running with {name} ({why})"));
        }
    }
    findings
}

fn discover(config: &Containers) -> Discovery {
    let mut discovery = Discovery {
        found: Vec::new(),
        problems: Vec::new(),
    };
    // The same container can be reachable through two sockets.
    let mut seen = HashSet::new();
    for socket in sockets(config) {
        match runtime::list_running(&socket) {
            Ok(containers) => {
                let runtime = runtime::runtime_name(&socket);
                for container in containers {
                    if seen.insert(container.id.clone()) {
                        discovery.found.push(Found { runtime, container });
                    }
                }
            }
            Err(error) => discovery.problems.push(socket_problem(&socket, &error)),
        }
    }
    discovery
}

fn sockets(config: &Containers) -> Vec<PathBuf> {
    let candidates = if config.sockets.is_empty() {
        DEFAULT_SOCKETS
            .iter()
            .map(PathBuf::from)
            .filter(|socket| socket.exists())
            .chain(rootless_podman_sockets(Path::new(RUN_USER)))
            .collect()
    } else {
        config.sockets.clone()
    };
    // `/var/run` is usually a link to `/run`: one socket, two names.
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|socket| seen.insert(fs::canonicalize(socket).unwrap_or_else(|_| socket.clone())))
        .collect()
}

// A rootless Podman API socket lives in its user's runtime directory.
fn rootless_podman_sockets(run_user: &Path) -> Vec<PathBuf> {
    let mut sockets: Vec<_> = fs::read_dir(run_user)
        .into_iter()
        .flatten()
        .flatten()
        .map(|user| user.path().join("podman/podman.sock"))
        .filter(|socket| socket.exists())
        .collect();
    sockets.sort();
    sockets
}

fn socket_problem(socket: &Path, error: &anyhow::Error) -> String {
    let denied = error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.kind() == ErrorKind::PermissionDenied);
    if denied {
        format!(
            "no access to {} (need group docker or root): {error:#}",
            socket.display()
        )
    } else {
        format!("cannot list containers on {}: {error:#}", socket.display())
    }
}

fn container_meta(runtime: &str, container: &RunningContainer) -> Container {
    Container {
        name: container.name.clone(),
        id: container.id.clone(),
        image: container.image.clone(),
        runtime: runtime.to_owned(),
    }
}

fn read_container(container: &RunningContainer) -> Result<(Root, Vec<AppCandidate>), String> {
    let path = PathBuf::from(format!("/proc/{}/root", container.pid));
    let root = Root::at(&path).map_err(|error| {
        let hint = if error.kind() == ErrorKind::PermissionDenied {
            " (need CAP_SYS_PTRACE and CAP_DAC_READ_SEARCH)"
        } else {
            ""
        };
        format!(
            "cannot read {} of container {}{hint}: {error}",
            path.display(),
            container.name
        )
    })?;
    let candidates = process_tree(container.pid)
        .into_iter()
        .filter_map(discover::process)
        .collect();
    Ok((root, candidates))
}

// The main process and its direct children, such as the workers of a process manager. The kernel
// lists children per thread; a process that forks from another thread is not found.
fn process_tree(pid: u32) -> Vec<u32> {
    let children =
        fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    std::iter::once(pid)
        .chain(
            children
                .split_whitespace()
                .filter_map(|child| child.parse().ok()),
        )
        .collect()
}

// Images often ship without apt lists or an apk cache: packages and repos are reported anyway,
// and the server resolves candidates from the repository indexes.
fn collect_in(root: &Root, container: &Container, candidates: &[AppCandidate]) -> Vec<Source> {
    let mut sources = system::collect(root);
    sources.extend(apps::collect(root, candidates));
    for source in &mut sources {
        source.kind = SourceKind::Container;
        source.container = Some(container.clone());
    }
    sources
}

fn collector_error(problems: &[String]) -> Option<CollectorError> {
    if problems.is_empty() {
        return None;
    }
    let mut message = problems
        .iter()
        .take(MAX_LISTED_PROBLEMS)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    if problems.len() > MAX_LISTED_PROBLEMS {
        message.push_str(&format!(
            "; and {} more",
            problems.len() - MAX_LISTED_PROBLEMS
        ));
    }
    Some(CollectorError {
        scope: ErrorScope::Containers,
        message,
    })
}

fn effective_capabilities() -> u64 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let hex = status
                .lines()
                .find_map(|line| line.strip_prefix("CapEff:"))?;
            u64::from_str_radix(hex.trim(), 16).ok()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_root(name: &str) -> Root {
        Root::at(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../testdata")
                .join(name),
        )
        .unwrap()
    }

    fn meta() -> Container {
        Container {
            name: "wiki".to_owned(),
            id: "4f1c".to_owned(),
            image: "ghcr.io/acme/wiki:2.3".to_owned(),
            runtime: "docker".to_owned(),
        }
    }

    #[test]
    fn an_alpine_container_reports_its_packages_and_repos_without_an_apk_cache() {
        let sources = collect_in(&fixture_root("apk/alpine-3.21"), &meta(), &[]);
        assert_eq!(sources.len(), 1);
        let source = &sources[0];
        assert_eq!(
            (
                source.kind,
                source.ecosystem.as_str(),
                source.location.as_str()
            ),
            (SourceKind::Container, "apk", "/")
        );
        assert_eq!(source.container, Some(meta()));
        assert!(!source.packages.is_empty() && !source.channel.repos.is_empty());
        assert!(source.packages.iter().all(|p| p.candidate.is_none()));
    }

    #[test]
    fn apps_inside_a_container_carry_the_container() {
        let app = AppCandidate {
            dir: "/npm".into(),
            exe: None,
        };
        let sources = collect_in(&fixture_root("node"), &meta(), &[app]);
        let node = sources.iter().find(|s| s.ecosystem == "npm").unwrap();
        assert_eq!(node.kind, SourceKind::Container);
        assert_eq!(node.container, Some(meta()));
        assert_eq!(node.app.as_deref(), Some("/npm"));
    }

    #[test]
    fn rootless_podman_sockets_are_found_per_user_directory() {
        let dir = std::env::temp_dir().join(format!("priscus-run-user-{}", std::process::id()));
        for uid in ["1000", "1001"] {
            fs::create_dir_all(dir.join(uid).join("podman")).unwrap();
            fs::write(dir.join(uid).join("podman/podman.sock"), "").unwrap();
        }
        fs::create_dir_all(dir.join("1002/podman")).unwrap();
        let found = rootless_podman_sockets(&dir);
        fs::remove_dir_all(&dir).ok();
        let relative: Vec<_> = found
            .iter()
            .map(|s| s.strip_prefix(&dir).unwrap())
            .collect();
        assert_eq!(
            relative,
            [
                Path::new("1000/podman/podman.sock"),
                Path::new("1001/podman/podman.sock")
            ]
        );
    }

    #[test]
    fn many_problems_become_one_bounded_containers_error() {
        let problems: Vec<String> = (1..=5).map(|n| format!("problem {n}")).collect();
        let error = collector_error(&problems).unwrap();
        assert_eq!(error.scope, ErrorScope::Containers);
        assert_eq!(error.message, "problem 1; problem 2; problem 3; and 2 more");
        assert_eq!(collector_error(&[]), None);
    }

    #[test]
    fn a_permission_error_names_the_socket_and_the_fix() {
        let denied = anyhow::Error::new(io::Error::from(ErrorKind::PermissionDenied));
        let message = socket_problem(Path::new("/run/docker.sock"), &denied);
        assert!(message.starts_with("no access to /run/docker.sock (need group docker or root)"));
    }

    #[test]
    fn disabled_containers_scan_nothing() {
        let config = Containers {
            enabled: false,
            sockets: Vec::new(),
        };
        assert_eq!(collect(&config), (Vec::new(), None));
    }
}
