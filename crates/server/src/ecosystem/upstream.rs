use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::pin::Pin;
use std::time::Duration;

use anyhow::Context;
use priscus_report::Channel;
use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::outbound;
use crate::config::{self, RegistryLimit};

const MAX_BODY_BYTES: usize = 32 << 20;
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Fetches one package, sending the stored `etag` as `If-None-Match` when there is one.
pub type Fetch =
    for<'a> fn(&'a Http, &'a str, Option<&'a str>) -> BoxFuture<'a, Result<Fetched, FetchError>>;

/// Fetches one package index from the mirror at the URL `IndexUrls` built, sending the stored
/// `etag` as `If-None-Match`. Only the versions of the `wanted` package names are kept.
pub type FetchIndex = for<'a> fn(
    &'a Http,
    &'a str,
    Option<&'a str>,
    &'a HashSet<String>,
) -> BoxFuture<'a, Result<IndexFetched, FetchError>>;

/// The URLs of the package indexes a source's repositories publish for a host architecture,
/// as the report names them (`amd64`, `arm64`). Repositories that cannot be fetched are left out.
pub type IndexUrls = fn(&Channel, &str) -> Vec<String>;

/// Where an ecosystem's "latest" comes from.
pub enum Upstream {
    /// One request per package to a registry, within `limit` unless the config overrides it.
    Registry { fetch: Fetch, limit: RegistryLimit },
    /// The host's candidate where the agent reports one. Otherwise the newest version in the
    /// package indexes of the source's repositories, each fetched once however many sources
    /// share it, within `limit` unless the config overrides it.
    RepoIndex {
        index_urls: IndexUrls,
        fetch_index: FetchIndex,
        limit: RegistryLimit,
    },
}

impl Upstream {
    /// The package indexes the repositories in a source's `channel` (as stored, JSON) publish
    /// for a host of architecture `arch`. A registry ecosystem has none.
    pub fn index_urls(&self, channel: &str, arch: &str) -> serde_json::Result<Vec<String>> {
        match self {
            Upstream::Registry { .. } => Ok(Vec::new()),
            Upstream::RepoIndex { index_urls, .. } => {
                Ok(index_urls(&serde_json::from_str(channel)?, arch))
            }
        }
    }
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
pub enum IndexFetched {
    NotModified,
    NotFound,
    Found {
        /// The highest version of each wanted package the index lists. Packages it does not
        /// list are absent.
        latest: HashMap<String, String>,
        etag: Option<String>,
    },
}

#[derive(Debug)]
pub struct FetchError {
    pub message: String,
}

impl FetchError {
    pub(super) fn get(url: &str, what: impl Display) -> FetchError {
        FetchError {
            message: format!("GET {url}: {what}"),
        }
    }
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
    allow_private_repos: bool,
}

impl Http {
    pub fn new(config: &config::Resolver) -> anyhow::Result<Http> {
        let contact = &config.contact;
        let version = env!("CARGO_PKG_VERSION");
        let user_agent = if contact.is_empty() {
            format!("priscus/{version}")
        } else {
            format!("priscus/{version} (+{contact})")
        };
        let mut builder = reqwest::Client::builder()
            .user_agent(user_agent)
            .redirect(outbound::redirect_policy(config.allow_private_repos));
        if !config.allow_private_repos {
            builder = builder.dns_resolver(outbound::PublicOnly);
        }
        let client = builder
            .build()
            .context("building the registry HTTP client")?;
        Ok(Http {
            client,
            pypi_url: "https://pypi.org".into(),
            npm_url: "https://registry.npmjs.org".into(),
            allow_private_repos: config.allow_private_repos,
        })
    }

    /// GETs `url`, conditionally when the stored `etag` is given. `timeout` covers the whole
    /// answer, body included.
    pub(super) async fn get(
        &self,
        url: &str,
        etag: Option<&str>,
        timeout: Duration,
    ) -> Result<Answer, FetchError> {
        let mut request = self.client.get(url).timeout(timeout);
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let request = request
            .build()
            .map_err(|e| FetchError::get(url, error_chain(&e.without_url())))?;
        if !self.allow_private_repos {
            outbound::check_literal(request.url())
                .map_err(|refusal| FetchError::get(url, refusal))?;
        }
        let response = self
            .client
            .execute(request)
            .await
            .map_err(|e| FetchError::get(url, error_chain(&e.without_url())))?;
        match response.status() {
            StatusCode::NOT_MODIFIED => Ok(Answer::NotModified),
            StatusCode::NOT_FOUND => Ok(Answer::NotFound),
            status if !status.is_success() => Err(FetchError::get(url, format!("status {status}"))),
            _ => Ok(Answer::Body(response)),
        }
    }

    /// GETs `url` and turns the JSON body into releases with `extract`.
    pub(super) async fn get_releases<T: DeserializeOwned>(
        &self,
        url: &str,
        etag: Option<&str>,
        compare: fn(&str, &str) -> Option<Ordering>,
        extract: impl FnOnce(T) -> (Vec<Release>, Option<String>),
    ) -> Result<Fetched, FetchError> {
        let response = match self.get(url, etag, REQUEST_TIMEOUT).await? {
            Answer::NotModified => return Ok(Fetched::NotModified),
            Answer::NotFound => return Ok(Fetched::NotFound),
            Answer::Body(response) => response,
        };
        let etag = etag_of(&response);
        let body = read_body(response, url, MAX_BODY_BYTES).await?;
        let parsed: T = serde_json::from_slice(&body).map_err(|e| FetchError::get(url, e))?;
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

/// The error and everything beneath it, `outer: inner: cause`. A request error's own text is
/// only "error sending request"; the reason (refused, timed out, bad certificate) is its source.
pub(crate) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        let text = inner.to_string();
        if !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = inner.source();
    }
    message
}

/// What a GET answered, when it did not fail.
pub(super) enum Answer {
    NotModified,
    NotFound,
    Body(reqwest::Response),
}

pub(super) fn etag_of(response: &reqwest::Response) -> Option<String> {
    response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// The whole body, refused once it passes `max_bytes`.
pub(super) async fn read_body(
    mut response: reqwest::Response,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| FetchError::get(url, error_chain(&e.without_url())))?
    {
        if body.len() + chunk.len() > max_bytes {
            return Err(FetchError::get(
                url,
                format!("body is over {max_bytes} bytes"),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// `2021-05-11T21:46:04.397919Z` to Unix seconds; `None` for anything else.
pub(super) fn unix_seconds(timestamp: &str) -> Option<i64> {
    // A registry that sends an odd date should not fail the whole package.
    timestamp
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_second())
}
