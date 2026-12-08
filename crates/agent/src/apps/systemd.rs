//! Apps run by systemd services that the config does not list (A2).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::AppCandidate;

#[derive(Debug, PartialEq)]
struct Service {
    id: String,
    main_pid: u32,
    working_directory: Option<PathBuf>,
    exec_path: Option<PathBuf>,
}

/// Running services that are not system daemons, as app candidates on the host. Failing to ask
/// systemd or dpkg only costs this discovery, not the run.
pub fn candidates() -> Vec<AppCandidate> {
    let services = match show_services() {
        Ok(services) => services,
        Err(error) => {
            log!("info", "no systemd services scanned", error = error);
            return Vec::new();
        }
    };
    let candidates: Vec<_> = services.iter().filter_map(candidate).collect();
    let exes: Vec<&Path> = candidates
        .iter()
        .filter_map(|candidate| candidate.exe.as_deref())
        .collect();
    let owned = dpkg_owned(&exes);
    candidates
        .into_iter()
        .filter(|candidate| !is_system_daemon(candidate, &owned))
        .collect()
}

// systemd shows `WorkingDirectory=!/x` for the optional `-/x` form and `~` for the user's home.
fn working_directory(value: &str) -> Option<PathBuf> {
    let path = value.strip_prefix('!').unwrap_or(value);
    (path.starts_with('/')).then(|| PathBuf::from(path))
}

// The first command of ExecStart: `{ path=/usr/bin/x ; argv[]=/usr/bin/x -a ; ignore_errors=no ; … }`.
fn exec_path(value: &str) -> Option<PathBuf> {
    let path = value.strip_prefix("{ path=")?.split(" ;").next()?;
    Some(PathBuf::from(path))
}

fn parse_show(text: &str) -> Vec<Service> {
    text.split("\n\n")
        .filter_map(|block| {
            let mut service = Service {
                id: String::new(),
                main_pid: 0,
                working_directory: None,
                exec_path: None,
            };
            for (key, value) in block.lines().filter_map(|line| line.split_once('=')) {
                match key {
                    "Id" => service.id = value.to_owned(),
                    "MainPID" => service.main_pid = value.parse().unwrap_or(0),
                    "WorkingDirectory" => service.working_directory = working_directory(value),
                    "ExecStart" if service.exec_path.is_none() => {
                        service.exec_path = exec_path(value)
                    }
                    _ => {}
                }
            }
            (!service.id.is_empty() && service.main_pid != 0).then_some(service)
        })
        .collect()
}

fn show_services() -> Result<Vec<Service>, String> {
    // A pattern, because `show` without a unit name describes the manager, not the services.
    let output = Command::new("systemctl")
        .args([
            "show",
            "--state=running",
            "--property=Id,MainPID,WorkingDirectory,ExecStart",
            "--no-pager",
            "*.service",
        ])
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| format!("running systemctl: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "systemctl show failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(parse_show(&String::from_utf8_lossy(&output.stdout)))
}

// The process itself is authoritative: the unit may start a wrapper that changes directory.
// Reading another user's process needs CAP_SYS_PTRACE, so the unit's own settings are the fallback.
fn candidate(service: &Service) -> Option<AppCandidate> {
    let proc = PathBuf::from(format!("/proc/{}", service.main_pid));
    let exe = fs::read_link(proc.join("exe"))
        .ok()
        .or_else(|| service.exec_path.clone());
    let dir = service
        .working_directory
        .clone()
        .or_else(|| fs::read_link(proc.join("cwd")).ok());
    let Some(dir) = dir else {
        log!(
            "warn",
            "systemd service skipped: no working directory",
            service = &service.id
        );
        return None;
    };
    Some(AppCandidate { dir, exe })
}

// dpkg-query treats these as patterns, so such a path could match files it does not name.
fn is_literal(path: &Path) -> bool {
    !path.to_string_lossy().contains(['*', '?', '[', '\\'])
}

fn dpkg_owned(exes: &[&Path]) -> HashSet<PathBuf> {
    let literal: Vec<_> = exes.iter().filter(|exe| is_literal(exe)).collect();
    if literal.is_empty() {
        return HashSet::new();
    }
    // Exit status 1 only says that some path has no owner.
    match Command::new("dpkg-query").arg("-S").args(literal).output() {
        Ok(output) => parse_owned(&String::from_utf8_lossy(&output.stdout)),
        Err(error) => {
            log!("info", "no dpkg ownership check", error = error.to_string());
            HashSet::new()
        }
    }
}

fn parse_owned(output: &str) -> HashSet<PathBuf> {
    output
        .lines()
        .filter(|line| !line.starts_with("diversion by "))
        .filter_map(|line| line.split_once(": "))
        .map(|(_, path)| PathBuf::from(path))
        .collect()
}

// Interpreters are dpkg packages too, so a package-owned exe alone does not make a service a
// system daemon: Node or Python run from an app directory must stay a candidate.
fn is_system_daemon(candidate: &AppCandidate, owned: &HashSet<PathBuf>) -> bool {
    candidate.dir == Path::new("/")
        && candidate
            .exe
            .as_ref()
            .is_some_and(|exe| owned.contains(exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOW: &str = include_str!("../../../../testdata/systemd/systemctl-show.txt");
    const OWNED: &str = include_str!("../../../../testdata/systemd/dpkg-query-S.txt");

    #[test]
    fn show_output_yields_running_services_with_a_process() {
        let services = parse_show(SHOW);
        let summary: Vec<_> = services
            .iter()
            .map(|s| {
                (
                    s.id.as_str(),
                    s.main_pid,
                    s.working_directory.as_deref(),
                    s.exec_path.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("ssh.service", 812, None, Some(Path::new("/usr/sbin/sshd"))),
                (
                    "blog.service",
                    1204,
                    Some(Path::new("/srv/blog")),
                    Some(Path::new("/srv/blog/.venv/bin/gunicorn"))
                ),
                (
                    "shop.service",
                    1377,
                    Some(Path::new("/srv/shop")),
                    Some(Path::new("/usr/bin/node"))
                ),
                (
                    "user@1000.service",
                    1450,
                    None,
                    Some(Path::new("/usr/lib/systemd/systemd"))
                ),
            ]
        );
    }

    #[test]
    fn dpkg_query_output_lists_owned_paths_and_skips_diversions() {
        let owned = parse_owned(OWNED);
        let mut paths: Vec<_> = owned.iter().map(|p| p.to_str().unwrap()).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                "/usr/bin/node",
                "/usr/lib/systemd/systemd",
                "/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2",
                "/usr/sbin/sshd",
            ]
        );
    }

    #[test]
    fn a_daemon_without_an_app_directory_is_excluded_but_an_interpreter_in_one_is_kept() {
        let owned = parse_owned(OWNED);
        let candidate = |dir: &str, exe: &str| AppCandidate {
            dir: dir.into(),
            exe: Some(exe.into()),
        };
        for (dir, exe, want) in [
            ("/", "/usr/sbin/sshd", true),
            ("/srv/shop", "/usr/bin/node", false),
            ("/", "/srv/blog/.venv/bin/gunicorn", false),
        ] {
            assert_eq!(
                is_system_daemon(&candidate(dir, exe), &owned),
                want,
                "{dir} {exe}"
            );
        }
    }

    #[test]
    fn working_directory_forms() {
        for (value, want) in [
            ("/srv/blog", Some("/srv/blog")),
            ("!/srv/shop", Some("/srv/shop")),
            ("~", None),
            ("", None),
        ] {
            assert_eq!(
                working_directory(value),
                want.map(PathBuf::from),
                "{value:?}"
            );
        }
    }

    #[test]
    fn paths_with_glob_characters_are_not_sent_to_dpkg_query() {
        assert!(is_literal(Path::new("/usr/bin/node")));
        assert!(!is_literal(Path::new("/opt/app[1]/run")));
    }
}
