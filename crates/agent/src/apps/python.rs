use std::path::{Path, PathBuf};

use priscus_report::Channel;

use super::{AppCandidate, AppCollector, Collected, package};
use crate::root::Root;

const VENV_DIRS: [&str; 3] = [".venv", "venv", "env"];
const SYSTEM_INSTALLERS: [&str; 5] = ["debian", "apk", "rpm", "dpkg", "pacman"];

pub struct Python;

impl AppCollector for Python {
    fn ecosystem(&self) -> &'static str {
        "pypi"
    }

    fn locate(&self, root: &Root, app: &AppCandidate) -> Option<PathBuf> {
        let from_exe = app.exe.as_deref().and_then(|exe| {
            exe.ancestors()
                .skip(1)
                .find(|dir| root.exists(&dir.join("pyvenv.cfg")))
                .map(Path::to_owned)
        });
        let venv = from_exe.or_else(|| {
            VENV_DIRS
                .iter()
                .map(|name| app.dir.join(name))
                .find(|dir| root.exists(&dir.join("pyvenv.cfg")))
        })?;
        site_packages(root, &venv)
    }

    fn read_from(&self, location: &Path) -> PathBuf {
        venv_root(location).to_owned()
    }

    fn collect(&self, root: &Root, location: &Path) -> Result<Collected, String> {
        let entries = root
            .read_dir(location)
            .map_err(|error| format!("reading {}: {error}", location.display()))?;
        let mut packages = Vec::new();
        for entry in entries {
            let name = entry.name.to_string_lossy();
            let path = location.join(&entry.name);
            let metadata = if name.ends_with(".dist-info") {
                if installed_by_system(root, &path) {
                    continue;
                }
                path.join("METADATA")
            } else if name.ends_with(".egg-info") {
                // Debian-style installs write the egg-info as a single PKG-INFO file.
                if entry.is_dir {
                    path.join("PKG-INFO")
                } else {
                    path
                }
            } else {
                continue;
            };
            match read_package(root, &metadata) {
                Ok(package) => packages.push(package),
                Err(error) => log!("warn", "skipping python package", error = &error),
            }
        }
        packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
        packages.dedup_by(|a, b| (&a.name, &a.version) == (&b.name, &b.version));
        Ok(Collected {
            packages,
            channel: Channel {
                python: python_minor(root, location),
                ..Channel::default()
            },
        })
    }
}

// Both layouts can exist, but the second is then a symlink to the first or holds only compiled
// modules; one location per venv keeps a package from being reported twice.
fn site_packages(root: &Root, venv: &Path) -> Option<PathBuf> {
    ["lib", "lib64"].iter().find_map(|lib| {
        let mut pythons: Vec<_> = root
            .read_dir(&venv.join(lib))
            .ok()?
            .into_iter()
            .filter(|entry| entry.is_dir && entry.name.to_string_lossy().starts_with("python3"))
            .map(|entry| entry.name)
            .collect();
        pythons.sort();
        pythons
            .into_iter()
            .map(|python| venv.join(lib).join(python).join("site-packages"))
            .find(|dir| root.exists(dir))
    })
}

// <venv>/lib/pythonX.Y/site-packages, as built by `site_packages`.
fn venv_root(site_packages: &Path) -> &Path {
    site_packages
        .ancestors()
        .nth(3)
        .expect("site-packages sits three levels below its venv")
}

fn installed_by_system(root: &Root, dist_info: &Path) -> bool {
    root.read_to_string(&dist_info.join("INSTALLER"))
        .is_ok_and(|installer| SYSTEM_INSTALLERS.contains(&installer.trim()))
}

fn read_package(root: &Root, file: &Path) -> Result<priscus_report::Package, String> {
    let text = root
        .read_to_string(file)
        .map_err(|error| format!("reading {}: {error}", file.display()))?;
    let (mut name, mut version) = (None, None);
    for line in text.lines().take_while(|line| !line.is_empty()) {
        let Some((header, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if header.eq_ignore_ascii_case("Name") {
            name = Some(value.to_owned());
        } else if header.eq_ignore_ascii_case("Version") {
            version = Some(value.to_owned());
        }
    }
    match (name, version) {
        (Some(name), Some(version)) => Ok(package(name, version, None)),
        _ => Err(format!(
            "{}: missing Name or Version header",
            file.display()
        )),
    }
}

fn python_minor(root: &Root, site_packages: &Path) -> Option<String> {
    let from_config = root
        .read_to_string(&venv_root(site_packages).join("pyvenv.cfg"))
        .ok()
        .and_then(|config| config_minor(&config));
    from_config.or_else(|| {
        let dir = site_packages.parent()?.file_name()?.to_str()?;
        Some(dir.strip_prefix("python")?.to_owned())
    })
}

// `version` is `3.12.3`; `version_info` (virtualenv) is `3.12.3.final.0`.
fn config_minor(config: &str) -> Option<String> {
    let version = config.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        matches!(key.trim(), "version" | "version_info").then(|| value.trim())
    })?;
    let mut parts = version.split('.');
    Some(format!("{}.{}", parts.next()?, parts.next()?))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::apps::collect;

    fn candidate(dir: &str, exe: Option<&str>) -> AppCandidate {
        AppCandidate {
            dir: dir.into(),
            exe: exe.map(Into::into),
        }
    }

    #[test]
    fn venvs_are_read_and_system_installed_dists_skipped() {
        let root = Root::at(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/python"
        )))
        .unwrap();
        // The third candidate is a running process: its exe leads to the venv of the first, so it adds nothing.
        let sources = collect(
            &root,
            &[
                candidate("/app", None),
                candidate("/other", None),
                candidate("/srv", Some("/app/.venv/bin/python")),
            ],
        );
        let want: Value =
            serde_json::from_str(include_str!("../../../../testdata/python/expected.json"))
                .unwrap();
        assert_eq!(serde_json::to_value(sources).unwrap(), want);
    }

    #[test]
    fn minor_version_comes_from_pyvenv_cfg_or_the_directory_name() {
        for (config, want) in [
            ("home = /usr/bin\nversion = 3.12.3\n", Some("3.12")),
            ("version_info = 3.11.9.final.0\n", Some("3.11")),
            ("home = /usr/bin\n", None),
        ] {
            assert_eq!(config_minor(config).as_deref(), want, "{config:?}");
        }
        let root = Root::at(Path::new("/")).unwrap();
        let location = Path::new("/nonexistent/venv/lib/python3.9/site-packages");
        assert_eq!(python_minor(&root, location).as_deref(), Some("3.9"));
    }
}
