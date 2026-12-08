use super::AppCandidate;
use crate::config::Apps;
use crate::root::Root;

// A path that is gone only warns: an app removed from the host must not fail every later run.
pub fn candidates(apps: &Apps, root: &Root) -> Vec<AppCandidate> {
    apps.paths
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
        .collect()
}
