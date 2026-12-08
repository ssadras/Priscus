use std::path::Path;

use super::Index;
use crate::root::Root;

const APT_CONF: &str = "/etc/apt/apt.conf";
const APT_CONF_DIR: &str = "/etc/apt/apt.conf.d";
const PREFERENCES: &str = "/etc/apt/preferences";
const PREFERENCES_DIR: &str = "/etc/apt/preferences.d";
const DEFAULT_RELEASE_PRIORITY: i32 = 990;

#[derive(Debug)]
enum Matcher {
    Version(String),
    Origin(String),
    Release(Vec<(ReleaseField, String)>),
}

#[derive(Debug, Clone, Copy)]
enum ReleaseField {
    Archive,
    Codename,
    Origin,
    Label,
    Component,
    Version,
    Architecture,
}

#[derive(Debug)]
struct Pin {
    packages: Vec<String>,
    matcher: Matcher,
    priority: i32,
}

/// The pins and target release that apt_preferences(5) lets an administrator set.
#[derive(Debug, Default)]
pub struct Preferences {
    pins: Vec<Pin>,
    default_release: Option<String>,
}

impl Preferences {
    pub fn load(root: &Root) -> Preferences {
        let preference_files = read_file(root, PREFERENCES).into_iter().chain(read_dir(
            root,
            PREFERENCES_DIR,
            |name| !name.contains('.') || name.ends_with(".pref"),
        ));
        let pins = preference_files
            .flat_map(|(path, text)| parse_pins(&text, &path))
            .collect();
        // Later settings override earlier ones, and apt.conf comes after apt.conf.d.
        let default_release = read_dir(root, APT_CONF_DIR, |_| true)
            .into_iter()
            .chain(read_file(root, APT_CONF))
            .filter_map(|(_, text)| default_release(&text))
            .next_back();
        Preferences {
            pins,
            default_release,
        }
    }

    /// The priority of one version of `name`, given every index that carries it (the dpkg status
    /// counts as one). A `Pin: version` decides alone. Otherwise the best index wins, where a pin
    /// naming the package beats the pins on `Package: *`.
    pub fn priority(&self, name: &str, version: &str, indexes: &[&Index]) -> i32 {
        let named = || self.pins.iter().filter(|pin| pin.is_named(name));
        let version_pin = named().find(|pin| match &pin.matcher {
            Matcher::Version(pattern) => glob_match(pattern, version),
            _ => false,
        });
        if let Some(pin) = version_pin {
            return pin.priority;
        }
        indexes
            .iter()
            .map(|index| {
                named()
                    .find(|pin| pin.matches_index(index))
                    .map_or_else(|| self.index_priority(index), |pin| pin.priority)
            })
            .max()
            .unwrap_or(0)
    }

    fn index_priority(&self, index: &Index) -> i32 {
        let general = self
            .pins
            .iter()
            .filter(|pin| pin.is_general())
            .find(|pin| pin.matches_index(index));
        if let Some(pin) = general {
            return pin.priority;
        }
        let targeted = self.default_release.as_deref().is_some_and(|target| {
            [&index.release.suite, &index.release.codename]
                .into_iter()
                .flatten()
                .any(|name| name.eq_ignore_ascii_case(target))
        });
        if targeted {
            DEFAULT_RELEASE_PRIORITY
        } else {
            index.base_priority
        }
    }
}

impl Pin {
    fn is_general(&self) -> bool {
        self.packages.iter().any(|pattern| pattern == "*")
    }

    fn is_named(&self, name: &str) -> bool {
        self.packages
            .iter()
            .any(|pattern| pattern != "*" && glob_match(pattern, name))
    }

    fn matches_index(&self, index: &Index) -> bool {
        match &self.matcher {
            Matcher::Version(_) => false,
            Matcher::Origin(site) => glob_match(site, &index.site),
            Matcher::Release(fields) => fields.iter().all(|(field, pattern)| {
                let release = &index.release;
                let actual = match field {
                    ReleaseField::Archive => &release.suite,
                    ReleaseField::Codename => &release.codename,
                    ReleaseField::Origin => &release.origin,
                    ReleaseField::Label => &release.label,
                    ReleaseField::Component => &index.component,
                    ReleaseField::Version => &release.version,
                    ReleaseField::Architecture => &index.arch,
                };
                actual.as_deref().is_some_and(|actual| match field {
                    // A release version also matches as a prefix: `v=24` pins `24.04`.
                    ReleaseField::Version => {
                        glob_match(pattern, actual)
                            || actual
                                .strip_prefix(pattern.as_str())
                                .is_some_and(|rest| rest.starts_with('.'))
                    }
                    _ => glob_match(pattern, actual),
                })
            }),
        }
    }
}

// Every apt configuration file is optional, so a missing or unreadable one is skipped.
fn read_file(root: &Root, path: &str) -> Option<(String, String)> {
    let text = root.read_to_string(Path::new(path)).ok()?;
    Some((path.to_owned(), text))
}

/// The files of `dir` that `keep` accepts, in name order, as apt reads its `.d` directories.
fn read_dir(root: &Root, dir: &str, keep: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut names: Vec<String> = root
        .read_dir(Path::new(dir))
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| !entry.is_dir)
        .filter_map(|entry| entry.name.into_string().ok())
        .filter(|name| keep(name))
        .collect();
    names.sort();
    names
        .iter()
        .filter_map(|name| read_file(root, &format!("{dir}/{name}")))
        .collect()
}

// Only the plain form `APT::Default-Release "stable";` is understood, not the nested `APT { ... }`.
fn default_release(conf: &str) -> Option<String> {
    conf.lines().rev().find_map(|line| {
        let value = line
            .trim()
            .strip_prefix("APT::Default-Release")?
            .trim()
            .strip_prefix('"')?;
        Some(value.split_once('"')?.0.to_owned())
    })
}

fn parse_pins(text: &str, path: &str) -> Vec<Pin> {
    let mut pins = Vec::new();
    for stanza in text.split("\n\n") {
        let (mut packages, mut pin, mut priority) = (None, None, None);
        for line in stanza.lines().filter(|line| !line.starts_with('#')) {
            let Some((field, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match field.trim() {
                "Package" => packages = Some(value),
                "Pin" => pin = Some(value),
                "Pin-Priority" => priority = Some(value),
                _ => {}
            }
        }
        let (Some(packages), Some(pin), Some(priority)) = (packages, pin, priority) else {
            if packages.is_some() || pin.is_some() || priority.is_some() {
                log!(
                    "warn",
                    "ignoring incomplete apt pin",
                    file = path,
                    stanza = stanza.trim()
                );
            }
            continue;
        };
        match parse_pin(packages, pin, priority) {
            Ok(pin) => pins.push(pin),
            Err(why) => log!(
                "warn",
                "ignoring unsupported apt pin",
                file = path,
                pin = pin,
                why = why
            ),
        }
    }
    pins
}

fn parse_pin(packages: &str, pin: &str, priority: &str) -> Result<Pin, String> {
    let packages: Vec<String> = packages.split_whitespace().map(str::to_owned).collect();
    if let Some(pattern) = packages
        .iter()
        .find(|pattern| pattern.starts_with('/') || pattern.contains('['))
    {
        return Err(format!("package pattern {pattern:?} is not a plain glob"));
    }
    let priority = priority
        .parse()
        .map_err(|_| format!("priority {priority:?} is not a number"))?;
    let (kind, spec) = pin.split_once(char::is_whitespace).unwrap_or((pin, ""));
    let spec = spec.trim();
    let matcher = match kind {
        "version" => Matcher::Version(spec.to_owned()),
        "origin" => Matcher::Origin(spec.trim_matches('"').to_owned()),
        "release" => Matcher::Release(parse_release_spec(spec)?),
        other => return Err(format!("pin type {other:?}")),
    };
    let pin = Pin {
        packages,
        matcher,
        priority,
    };
    if pin.is_general() && matches!(pin.matcher, Matcher::Version(_)) {
        return Err("a version pin needs a package name".to_owned());
    }
    Ok(pin)
}

fn parse_release_spec(spec: &str) -> Result<Vec<(ReleaseField, String)>, String> {
    if !spec.contains('=') {
        // A bare word is an archive, or a release version when it starts with a digit.
        let field = if spec.starts_with(|c: char| c.is_ascii_digit()) {
            ReleaseField::Version
        } else {
            ReleaseField::Archive
        };
        return Ok(vec![(field, spec.to_owned())]);
    }
    spec.split(',')
        .map(|pair| {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("release term {pair:?}"))?;
            let field = match key.trim() {
                "a" => ReleaseField::Archive,
                "n" => ReleaseField::Codename,
                "o" => ReleaseField::Origin,
                "l" => ReleaseField::Label,
                "c" => ReleaseField::Component,
                "v" => ReleaseField::Version,
                "b" => ReleaseField::Architecture,
                other => return Err(format!("release key {other:?}")),
            };
            let value = value.trim();
            if value.starts_with('/') {
                return Err(format!("regular expression {value:?}"));
            }
            Ok((field, value.to_owned()))
        })
        .collect()
}

/// Case-insensitive match with `*` and `?`, like apt's use of fnmatch with FNM_CASEFOLD.
fn glob_match(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                backtrack = Some((p, t));
                p += 1;
            }
            Some(&byte) if byte == b'?' || byte.eq_ignore_ascii_case(&text[t]) => {
                p += 1;
                t += 1;
            }
            _ => {
                let Some((star, matched)) = backtrack else {
                    return false;
                };
                (p, t) = (star + 1, matched + 1);
                backtrack = Some((star, matched + 1));
            }
        }
    }
    pattern[p..].iter().all(|&byte| byte == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::apt::release::Release;

    fn index(suite: &str, site: &str, base_priority: i32) -> Index {
        Index {
            release: Release {
                origin: Some("Ubuntu".to_owned()),
                suite: Some(suite.to_owned()),
                codename: Some("noble".to_owned()),
                ..Release::default()
            },
            site: site.to_owned(),
            component: Some("main".to_owned()),
            arch: Some("amd64".to_owned()),
            base_priority,
        }
    }

    fn preferences(text: &str) -> Preferences {
        Preferences {
            pins: parse_pins(text, "test"),
            default_release: None,
        }
    }

    #[test]
    fn globs_match_like_fnmatch() {
        for (pattern, text, want) in [
            ("*", "anything", true),
            ("lib*-dev", "libssl-dev", true),
            ("lib*-dev", "libssl", false),
            ("l?b", "lib", true),
            ("noble", "NOBLE", true),
            ("24.04*", "24.04.1", true),
            ("a*b*c", "axxbxxc", true),
            ("a*b*c", "axxbxx", false),
        ] {
            assert_eq!(glob_match(pattern, text), want, "{pattern} vs {text}");
        }
    }

    #[test]
    fn a_named_release_pin_beats_the_general_one() {
        let preferences = preferences(
            "Package: *\nPin: release a=noble-updates\nPin-Priority: 600\n\n\
             Package: curl lib*\nPin: release a=noble-updates\nPin-Priority: 200\n",
        );
        let updates = index("noble-updates", "archive.ubuntu.com", 500);
        assert_eq!(preferences.priority("curl", "1", &[&updates]), 200);
        assert_eq!(preferences.priority("libfoo", "1", &[&updates]), 200);
        assert_eq!(preferences.priority("bash", "1", &[&updates]), 600);
    }

    #[test]
    fn a_version_pin_decides_alone() {
        let preferences = preferences("Package: curl\nPin: version 8.5*\nPin-Priority: 1001\n");
        let updates = index("noble-updates", "archive.ubuntu.com", 500);
        assert_eq!(preferences.priority("curl", "8.5.0-2", &[&updates]), 1001);
        assert_eq!(preferences.priority("curl", "8.6.0-1", &[&updates]), 500);
    }

    #[test]
    fn origin_and_target_release_set_index_priorities() {
        let mut preferences =
            preferences("Package: *\nPin: origin security.ubuntu.com\nPin-Priority: 700\n");
        preferences.default_release = Some("noble-updates".to_owned());
        let security = index("noble-security", "security.ubuntu.com", 500);
        let updates = index("noble-updates", "archive.ubuntu.com", 500);
        let backports = index("noble-backports", "archive.ubuntu.com", 100);
        assert_eq!(preferences.priority("bash", "1", &[&security]), 700);
        assert_eq!(preferences.priority("bash", "1", &[&updates]), 990);
        assert_eq!(preferences.priority("bash", "1", &[&backports]), 100);
        assert_eq!(
            preferences.priority("bash", "1", &[&backports, &security]),
            700
        );
    }

    #[test]
    fn unsupported_pins_are_dropped() {
        for text in [
            "Package: /^lib/\nPin: release a=x\nPin-Priority: 1\n",
            "Package: a\nPin: release x=y\nPin-Priority: 1\n",
            "Package: a\nPin: release a=/x.*/\nPin-Priority: 1\n",
            "Package: *\nPin: version 1*\nPin-Priority: 1\n",
            "Package: a\nPin: mystery\nPin-Priority: 1\n",
            "Package: a\nPin: release a=x\nPin-Priority: high\n",
            "Package: a\nPin: release a=x\n",
        ] {
            assert!(preferences(text).pins.is_empty(), "{text}");
        }
    }

    #[test]
    fn release_specs_accept_bare_archives_and_versions() {
        let updates = index("noble-updates", "archive.ubuntu.com", 500);
        let mut with_version = index("noble-updates", "archive.ubuntu.com", 500);
        with_version.release.version = Some("24.04".to_owned());
        let preferences = preferences(
            "Package: a\nPin: release noble-updates\nPin-Priority: 10\n\n\
             Package: b\nPin: release 24\nPin-Priority: 20\n\n\
             Package: c\nPin: release o=Ubuntu, n=noble, c=main\nPin-Priority: 30\n",
        );
        assert_eq!(preferences.priority("a", "1", &[&updates]), 10);
        assert_eq!(preferences.priority("b", "1", &[&updates]), 500);
        assert_eq!(preferences.priority("b", "1", &[&with_version]), 20);
        assert_eq!(preferences.priority("c", "1", &[&updates]), 30);
    }

    #[test]
    fn default_release_is_read_from_plain_assignments() {
        assert_eq!(
            default_release("// c\nAPT::Default-Release \"stable\";\n").as_deref(),
            Some("stable")
        );
        assert_eq!(default_release("APT { Default-Release \"x\"; }"), None);
    }
}
