pub mod discover;
mod node;
mod python;
mod systemd;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use priscus_report::{Channel, Package, Source, SourceKind};

use crate::root::Root;

pub struct AppCandidate {
    pub dir: PathBuf,
    pub exe: Option<PathBuf>,
}

pub struct Collected {
    pub packages: Vec<Package>,
    pub channel: Channel,
}

pub trait AppCollector {
    fn ecosystem(&self) -> &'static str;
    /// Where this ecosystem's packages live for this candidate, if it has any.
    fn locate(&self, root: &Root, app: &AppCandidate) -> Option<PathBuf>;
    /// What is read at `location`: a venv root or a `node_modules` directory, not always the location itself.
    fn read_from(&self, location: &Path) -> PathBuf;
    fn collect(&self, root: &Root, location: &Path) -> Result<Collected, String>;
}

fn collectors() -> Vec<Box<dyn AppCollector>> {
    vec![Box::new(python::Python), Box::new(node::Node)]
}

fn package(name: String, version: String, direct: Option<bool>) -> Package {
    Package {
        name,
        version,
        candidate: None,
        repo: None,
        arch: None,
        direct,
    }
}

/// Two candidates that resolve to the same location (two workers of one app) yield one source.
/// A failing collector yields a broken source rather than an error for the whole run.
pub fn collect(root: &Root, candidates: &[AppCandidate]) -> Vec<Source> {
    let collectors = collectors();
    let mut claimed = HashSet::new();
    let mut sources = Vec::new();
    for candidate in candidates {
        for collector in &collectors {
            let Some(location) = collector.locate(root, candidate) else {
                continue;
            };
            if !claimed.insert((collector.ecosystem(), location.clone())) {
                continue;
            }
            let (collected, error) = match collector.collect(root, &location) {
                Ok(collected) => (collected, None),
                Err(error) => {
                    log!(
                        "warn",
                        "app collector failed",
                        ecosystem = collector.ecosystem(),
                        location = location.display().to_string(),
                        error = &error
                    );
                    (
                        Collected {
                            packages: Vec::new(),
                            channel: Channel::default(),
                        },
                        Some(error),
                    )
                }
            };
            sources.push(Source {
                kind: SourceKind::App,
                ecosystem: collector.ecosystem().to_owned(),
                location: location.display().to_string(),
                app: Some(candidate.dir.display().to_string()),
                container: None,
                read_from: collector.read_from(&location).display().to_string(),
                channel: collected.channel,
                packages: collected.packages,
                error,
            });
        }
    }
    sources
}
