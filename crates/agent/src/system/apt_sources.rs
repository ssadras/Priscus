use std::io;
use std::path::Path;

use priscus_report::Repo;

use crate::root::Root;

const SOURCES_LIST: &str = "/etc/apt/sources.list";
const SOURCES_DIR: &str = "/etc/apt/sources.list.d";

/// The binary repositories apt is configured with, in the order apt reads them. A file that is
/// missing or unreadable only drops its own repositories.
pub fn read_repos(root: &Root) -> Vec<Repo> {
    let mut repos = read_file(root, Path::new(SOURCES_LIST), parse_one_line);
    let mut names: Vec<_> = match root.read_dir(Path::new(SOURCES_DIR)) {
        Ok(entries) => entries
            .into_iter()
            .filter_map(|entry| entry.name.into_string().ok())
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            log!(
                "warn",
                "reading apt sources directory",
                path = SOURCES_DIR,
                error = error
            );
            Vec::new()
        }
    };
    names.sort();
    for name in names {
        let parse = match name.rsplit_once('.') {
            Some((_, "list")) => parse_one_line,
            Some((_, "sources")) => parse_deb822,
            _ => continue,
        };
        repos.extend(read_file(root, &Path::new(SOURCES_DIR).join(name), parse));
    }
    repos
}

fn read_file(root: &Root, path: &Path, parse: fn(&str) -> Vec<Repo>) -> Vec<Repo> {
    match root.read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            log!(
                "warn",
                "reading apt sources",
                path = path.display(),
                error = error
            );
            Vec::new()
        }
    }
}

/// `deb [options] uri suite [component...]`, one repository per line. `deb-src` lines are source
/// repositories, which never supply installed packages.
fn parse_one_line(text: &str) -> Vec<Repo> {
    text.lines().filter_map(parse_one_line_entry).collect()
}

fn parse_one_line_entry(line: &str) -> Option<Repo> {
    let line = line.split('#').next()?;
    let mut words = line.split_whitespace();
    if words.next()? != "deb" {
        return None;
    }
    let mut words = words.peekable();
    // Options are written `[arch=amd64 signed-by=/k.gpg]`, with or without spaces inside the brackets.
    if words.peek().is_some_and(|word| word.starts_with('[')) {
        for word in words.by_ref() {
            if word.ends_with(']') {
                break;
            }
        }
    }
    let uri = words.next()?;
    let suite = words.next()?;
    Some(Repo {
        uri: uri.to_owned(),
        suite: Some(suite.to_owned()),
        components: words.map(str::to_owned).collect(),
    })
}

/// One paragraph per stanza; `URIs` and `Suites` may each list several values, and every pair
/// is a repository of its own.
fn parse_deb822(text: &str) -> Vec<Repo> {
    let mut repos = Vec::new();
    let mut stanza = Stanza::default();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        if line.trim().is_empty() {
            repos.extend(std::mem::take(&mut stanza).into_repos());
        } else if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = stanza.fields.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
        } else if let Some((field, value)) = line.split_once(':') {
            stanza
                .fields
                .push((field.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    repos.extend(stanza.into_repos());
    repos
}

#[derive(Default)]
struct Stanza {
    /// Lowercased field names with their values, continuation lines joined by spaces.
    fields: Vec<(String, String)>,
}

impl Stanza {
    fn words(&self, field: &str) -> impl Iterator<Item = &str> {
        self.fields
            .iter()
            .filter(move |(name, _)| name == field)
            .flat_map(|(_, value)| value.split_whitespace())
    }

    fn into_repos(self) -> Vec<Repo> {
        let is_disabled = self
            .words("enabled")
            .any(|value| matches!(value.to_ascii_lowercase().as_str(), "no" | "false"));
        if is_disabled || !self.words("types").any(|kind| kind == "deb") {
            return Vec::new();
        }
        let components: Vec<String> = self.words("components").map(str::to_owned).collect();
        let mut repos = Vec::new();
        for uri in self.words("uris") {
            for suite in self.words("suites") {
                repos.push(Repo {
                    uri: uri.to_owned(),
                    suite: Some(suite.to_owned()),
                    components: components.clone(),
                });
            }
        }
        repos
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn repo(uri: &str, suite: &str, components: &[&str]) -> Repo {
        Repo {
            uri: uri.to_owned(),
            suite: Some(suite.to_owned()),
            components: components.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn read_fixture(name: &str) -> Value {
        let tree = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/apt/sources");
        let repos = read_repos(&Root::at(&tree.join(name)).unwrap());
        serde_json::to_value(repos).unwrap()
    }

    fn expected(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn reads_the_deb822_file_of_debian_13() {
        let want = expected(include_str!(
            "../../../../testdata/apt/sources/debian13.expected.json"
        ));
        assert_eq!(read_fixture("debian13"), want);
    }

    #[test]
    fn reads_the_deb822_file_of_ubuntu_24_04() {
        let want = expected(include_str!(
            "../../../../testdata/apt/sources/ubuntu2404.expected.json"
        ));
        assert_eq!(read_fixture("ubuntu2404"), want);
    }

    #[test]
    fn reads_a_legacy_list_with_a_third_party_repository() {
        let want = expected(include_str!(
            "../../../../testdata/apt/sources/legacy.expected.json"
        ));
        assert_eq!(read_fixture("legacy"), want);
    }

    #[test]
    fn one_line_entries_skip_source_repositories_comments_and_options() {
        let text = "# main\ndeb-src http://a/debian trixie main\n\ndeb [ arch=amd64 signed-by=/k.gpg ] http://a/debian trixie main contrib # trailing\ndeb http://b/x ./\n";
        assert_eq!(
            parse_one_line(text),
            [
                repo("http://a/debian", "trixie", &["main", "contrib"]),
                repo("http://b/x", "./", &[]),
            ]
        );
    }

    #[test]
    fn deb822_expands_uris_and_suites_and_skips_disabled_stanzas() {
        let text = "Types: deb deb-src\nURIs: http://a/x http://b/x\nSuites: one two\nComponents: main\n  contrib\n\nTypes: deb\nEnabled: no\nURIs: http://c/x\nSuites: three\n\nTypes: deb-src\nURIs: http://d/x\nSuites: four\n";
        let main = ["main", "contrib"];
        assert_eq!(
            parse_deb822(text),
            [
                repo("http://a/x", "one", &main),
                repo("http://a/x", "two", &main),
                repo("http://b/x", "one", &main),
                repo("http://b/x", "two", &main),
            ]
        );
    }
}
