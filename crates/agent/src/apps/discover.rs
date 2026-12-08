use std::fs;
use std::path::PathBuf;

use super::{AppCandidate, systemd};
use crate::config::Apps;
use crate::root::Root;

// A path that is gone only warns: an app removed from the host must not fail every later run.
pub fn candidates(apps: &Apps, root: &Root) -> Vec<AppCandidate> {
    let mut candidates: Vec<_> = apps
        .paths
        .iter()
        .filter(|path| {
            let exists = root.exists(path);
            if !exists {
                log!(
                    "warn",
                    "app path does not exist",
                    path = path.display().to_string()
                );
            }
            exists
        })
        .map(|path| AppCandidate {
            dir: path.clone(),
            exe: None,
        })
        .collect();
    if apps.systemd {
        candidates.extend(systemd::candidates());
    }
    candidates
}

/// `/proc/<pid>/cwd` and `exe` resolve in the process's own mount namespace, so for a container's
/// process they are paths inside the container. Without CAP_SYS_PTRACE they cannot be read.
pub fn process(pid: u32) -> Option<AppCandidate> {
    let proc = PathBuf::from(format!("/proc/{pid}"));
    let dir = match fs::read_link(proc.join("cwd")) {
        Ok(dir) => dir,
        Err(error) => {
            log!(
                "warn",
                "process skipped",
                pid = pid,
                error = error.to_string()
            );
            return None;
        }
    };
    Some(AppCandidate {
        dir,
        exe: fs::read_link(proc.join("exe")).ok(),
    })
}
