use std::cmp::Ordering;
use std::pin::Pin;
use std::time::Duration;

use anyhow::Context;
use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config::RegistryLimit;

const MAX_BODY_BYTES: usize = 32 << 20;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Fetches one package, sending the stored `etag` as `If-None-Match` when there is one.
pub type Fetch =
    for<'a> fn(&'a Http, &'a str, Option<&'a str>) -> BoxFuture<'a, Result<Fetched, FetchError>>;

/// Where an ecosystem's "latest" comes from.
pub enum Upstream {
    /// One request per package to a registry, within `limit` unless the config overrides it.
    Registry { fetch: Fetch, limit: RegistryLimit },
    /// The host's own candidate, reported by the agent. No request is made.
    HostCandidate,
}

#[derive(Debug)]
pub enum Fetched {
    NotModified,
    NotFound,
    Found {
        /// Ascending by the ecosystem's `compare`; versions it cannot parse are left out.
        releases: Vec<Release>,
        /// The registry's own "latest" pointer, where it has one.
        latest_tag: Option<String>,
        etag: Option<String>,
    },
}

#[derive(Debug)]
pub struct FetchError {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredRelease", into = "StoredRelease")]
pub struct Release {
    pub version: String,
    pub released_at: Option<i64>,
    pub prerelease: bool,
    pub yanked: bool,
    pub deprecated: bool,
    pub requires_python: Option<String>,
}

/// How a release is stored in `upstream.releases`:
/// `[version, released_at | null, flags, requires_python | null]`, where `flags` holds
/// `p` (pre-release), `y` (yanked) and `d` (deprecated).
type StoredRelease = (String, Option<i64>, String, Option<String>);

impl From<Release> for StoredRelease {
    fn from(release: Release) -> Self {
        let flags = [
            (release.prerelease, 'p'),
            (release.yanked, 'y'),
            (release.deprecated, 'd'),
        ];
        let flags = flags
            .into_iter()
            .filter_map(|(is_set, letter)| is_set.then_some(letter))
            .collect();
        (
            release.version,
            release.released_at,
            flags,
            release.requires_python,
        )
    }
}

impl From<StoredRelease> for Release {
    fn from((version, released_at, flags, requires_python): StoredRelease) -> Self {
        Release {
            version,
            released_at,
            prerelease: flags.contains('p'),
            yanked: flags.contains('y'),
            deprecated: flags.contains('d'),
            requires_python,
        }
    }
}

/// HTTP client and registry base URLs, which tests point at a local server.
pub struct Http {
    client: reqwest::Client,
    pub pypi_url: String,
    pub npm_url: String,
}

impl Http {
    pub fn new(contact: &str) -> anyhow::Result<Http> {
        let version = env!("CARGO_PKG_VERSION");
        let user_agent = if contact.is_empty() {
            format!("priscus/{version}")
        } else {
            format!("priscus/{version} (+{contact})")
        };
        let client = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .context("building the registry HTTP client")?;
        Ok(Http {
            client,
            pypi_url: "https://pypi.org".into(),
            npm_url: "https://registry.npmjs.org".into(),
        })
    }

    /// GETs `url` and turns the JSON body into releases with `extract`.
    pub(super) async fn get_releases<T: DeserializeOwned>(
        &self,
        url: &str,
        etag: Option<&str>,
        compare: fn(&str, &str) -> Option<Ordering>,
        extract: impl FnOnce(T) -> (Vec<Release>, Option<String>),
    ) -> Result<Fetched, FetchError> {
        let fail = |what: &dyn std::fmt::Display| FetchError {
            message: format!("GET {url}: {what}"),
        };
        let mut request = self.client.get(url);
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let mut response = request.send().await.map_err(|e| fail(&e.without_url()))?;
        match response.status() {
            StatusCode::NOT_MODIFIED => return Ok(Fetched::NotModified),
            StatusCode::NOT_FOUND => return Ok(Fetched::NotFound),
            status if !status.is_success() => return Err(fail(&format!("status {status}"))),
            _ => {}
        }
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| fail(&e.without_url()))? {
            if body.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(fail(&format!("body is over {MAX_BODY_BYTES} bytes")));
            }
            body.extend_from_slice(&chunk);
        }
        let parsed: T = serde_json::from_slice(&body).map_err(|e| fail(&e))?;
        let (mut releases, latest_tag) = extract(parsed);
        // Sorting needs a total order, so versions without one are dropped.
        releases.retain(|release| compare(&release.version, &release.version).is_some());
        releases.sort_by(|a, b| compare(&a.version, &b.version).unwrap_or(Ordering::Equal));
        Ok(Fetched::Found {
            releases,
            latest_tag,
            etag,
        })
    }
}

/// `2021-05-11T21:46:04.397919Z` to Unix seconds; `None` for anything else.
pub(super) fn unix_seconds(timestamp: &str) -> Option<i64> {
    // A registry that sends an odd date should not fail the whole package.
    timestamp
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_second())
}
