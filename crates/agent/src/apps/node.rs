use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use priscus_report::Channel;
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::{AppCandidate, AppCollector, Collected, package};
use crate::root::Root;

pub struct Node;

#[derive(Deserialize)]
struct PackageJson {
    name: String,
    version: String,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    dependencies: BTreeMap<String, IgnoredAny>,
    #[serde(default, rename = "optionalDependencies")]
    optional_dependencies: BTreeMap<String, IgnoredAny>,
    #[serde(default, rename = "devDependencies")]
    dev_dependencies: BTreeMap<String, IgnoredAny>,
}

impl AppCollector for Node {
    fn ecosystem(&self) -> &'static str {
        "npm"
    }

    fn locate(&self, root: &Root, app: &AppCandidate) -> Option<PathBuf> {
        root.metadata(&app.dir.join("node_modules"))
            .ok()?
            .is_dir()
            .then(|| app.dir.clone())
    }

    fn read_from(&self, location: &Path) -> PathBuf {
        location.join("node_modules")
    }

    fn collect(&self, root: &Root, location: &Path) -> Result<Collected, String> {
        let mut walk = Walk {
            root,
            seen: HashSet::new(),
            found: BTreeSet::new(),
        };
        walk.modules(&self.read_from(location))
            .map_err(|error| error.to_string())?;
        let declared = declared_dependencies(root, location);
        let packages = walk
            .found
            .into_iter()
            .map(|(name, version)| {
                let direct = declared.as_ref().map(|names| names.contains(&name));
                package(name, version, direct)
            })
            .collect();
        Ok(Collected {
            packages,
            channel: Channel::default(),
        })
    }
}

struct Walk<'a> {
    root: &'a Root,
    // Workspace links and pnpm's store point back into the tree; each real directory is read once.
    seen: HashSet<(u64, u64)>,
    found: BTreeSet<(String, String)>,
}

impl Walk<'_> {
    fn modules(&mut self, path: &Path) -> io::Result<()> {
        let read = self.root.read_dir(path).map_err(|error| {
            io::Error::new(error.kind(), format!("reading {}: {error}", path.display()))
        });
        let Some(entries) = missing_ok(read)? else {
            return Ok(());
        };
        for entry in entries {
            let name = entry.name.to_string_lossy();
            if name == ".pnpm" {
                let store = path.join(&entry.name);
                for slot in self.root.read_dir(&store)? {
                    self.modules(&store.join(slot.name).join("node_modules"))?;
                }
            } else if name.starts_with('@') {
                let scope = path.join(&entry.name);
                for scoped in self.root.read_dir(&scope)? {
                    self.package(&scope.join(scoped.name))?;
                }
            } else if !name.starts_with('.') {
                self.package(&path.join(&entry.name))?;
            }
        }
        Ok(())
    }

    fn package(&mut self, dir: &Path) -> io::Result<()> {
        let Some(metadata) = missing_ok(self.root.metadata(dir))? else {
            return Ok(());
        };
        if !self.seen.insert((metadata.dev(), metadata.ino())) {
            return Ok(());
        }
        let manifest = dir.join("package.json");
        if let Some(text) = missing_ok(self.root.read_to_string(&manifest))? {
            match serde_json::from_str::<PackageJson>(&text) {
                Ok(PackageJson { name, version }) => {
                    self.found.insert((name, version));
                }
                Err(error) => log!(
                    "warn",
                    "skipping node package",
                    path = manifest.display().to_string(),
                    error = error.to_string()
                ),
            }
        }
        self.modules(&dir.join("node_modules"))
    }
}

// A dangling link, or a plain file where a package directory was expected, is not an error.
fn missing_ok<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

// The manifest only labels packages: a missing or broken one leaves `direct` unknown.
fn declared_dependencies(root: &Root, app_dir: &Path) -> Option<BTreeSet<String>> {
    let path = app_dir.join("package.json");
    let text = root.read_to_string(&path).ok()?;
    let manifest: Manifest = serde_json::from_str(&text)
        .inspect_err(|error| {
            log!(
                "warn",
                "ignoring app manifest",
                path = path.display().to_string(),
                error = error.to_string()
            )
        })
        .ok()?;
    Some(
        [
            manifest.dependencies,
            manifest.optional_dependencies,
            manifest.dev_dependencies,
        ]
        .into_iter()
        .flat_map(BTreeMap::into_keys)
        .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use serde_json::Value;

    use super::*;
    use crate::apps::collect;

    fn candidate(dir: &str) -> AppCandidate {
        AppCandidate {
            dir: dir.into(),
            exe: None,
        }
    }

    #[test]
    fn npm_and_pnpm_trees_are_read_with_direct_dependencies() {
        let root = Root::at(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/node"
        )))
        .unwrap();
        let sources = collect(&root, &[candidate("/npm"), candidate("/pnpm")]);
        let want: Value =
            serde_json::from_str(include_str!("../../../../testdata/node/expected.json")).unwrap();
        assert_eq!(serde_json::to_value(sources).unwrap(), want);
    }

    #[test]
    fn symlink_loops_are_read_once() {
        let dir = std::env::temp_dir().join(format!("priscus-node-loop-{}", std::process::id()));
        let package = dir.join("node_modules/a");
        fs::create_dir_all(package.join("node_modules")).unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"a","version":"1.0.0"}"#,
        )
        .unwrap();
        symlink("../../a", package.join("node_modules/self")).unwrap();
        let root = Root::at(&dir).unwrap();
        let collected = Node.collect(&root, Path::new("/")).unwrap();
        // Best effort: a leftover temp directory must not fail the test run.
        fs::remove_dir_all(&dir).ok();
        let names: Vec<_> = collected
            .packages
            .iter()
            .map(|p| (&p.name[..], &p.version[..], p.direct))
            .collect();
        assert_eq!(names, [("a", "1.0.0", None)]);
    }
}
