use std::collections::HashMap;
use std::io::Read;
use std::sync::Mutex;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use flate2::read::GzDecoder;
use priscus_report::{FORMAT, Report, supported};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ApiError;
use crate::AppState;
use crate::auth::AuthenticatedHost;
use crate::drift::{self, Scope};
use crate::ingest::{IngestError, ingest};

pub const MAX_COMPRESSED_BYTES: usize = 16 << 20;
const MAX_DECODED_BYTES: u64 = 64 << 20;
const MAX_SOURCES: usize = 1_000;
const MAX_PACKAGES: usize = 200_000;
const MAX_NAME_BYTES: usize = 256;
const MAX_TEXT_BYTES: usize = 1_024;

/// A host reports a few times a day. This allows a burst of `BURST` reports, such as repeated
/// manual runs, and then one every `INTERVAL_SECS`, so a leaked host token cannot be used to
/// keep the database writer busy.
const BURST: i64 = 10;
const INTERVAL_SECS: i64 = 30;

/// Generic cell rate algorithm: one number per host, the time at which its allowance is spent.
#[derive(Default)]
pub struct ReportThrottle {
    spent_until: Mutex<HashMap<i64, i64>>,
}

impl ReportThrottle {
    /// `Err` holds the seconds to wait.
    fn admit(&self, host_id: i64, now: i64) -> Result<(), u64> {
        let mut spent_until = self.spent_until.lock().expect("throttle mutex poisoned");
        let spent = spent_until.entry(host_id).or_insert(now);
        *spent = (*spent).max(now);
        let wait = *spent - now - (BURST - 1) * INTERVAL_SECS;
        if wait > 0 {
            return Err(wait.unsigned_abs());
        }
        *spent += INTERVAL_SECS;
        Ok(())
    }
}

#[derive(Serialize, TS)]
pub struct Accepted {
    host: String,
}

pub async fn post(
    State(state): State<AppState>,
    host: AuthenticatedHost,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Accepted>, ApiError> {
    state
        .report_throttle
        .admit(host.id, crate::now())
        .map_err(|retry_after_secs| ApiError::RateLimited { retry_after_secs })?;
    let is_gzip = match headers
        .get(header::CONTENT_ENCODING)
        .map(|value| value.as_bytes())
    {
        None | Some(b"identity") => false,
        Some(b"gzip") => true,
        Some(_) => {
            return Err(ApiError::UnsupportedFormat(
                "Content-Encoding must be gzip or identity".into(),
            ));
        }
    };
    let report = tokio::task::spawn_blocking(move || parse(&body, is_gzip))
        .await
        .map_err(anyhow::Error::from)??;

    let host_id = host.id;
    let now = crate::now();
    let outcome = state
        .db
        .write(move |conn| match ingest(conn, host_id, &report, now) {
            Ok(outcome) => {
                drift::recompute(conn, Scope::Host(host_id), now)?;
                Ok(Ok(outcome))
            }
            // Only a database error may roll the transaction back; the others happen before any write.
            Err(IngestError::Database(error)) => Err(error),
            Err(IngestError::Conflict(message)) => Ok(Err(ApiError::Conflict(message))),
            Err(IngestError::InvalidGeneratedAt(error)) => Ok(Err(ApiError::BadRequest(format!(
                "generated_at is not an RFC 3339 time: {error}"
            )))),
        })
        .await??;

    if !outcome.new_package_ids.is_empty() {
        state.resolver_wake.notify_one();
    }
    Ok(Json(Accepted {
        host: outcome.host_name,
    }))
}

fn parse(body: &[u8], is_gzip: bool) -> Result<Report, ApiError> {
    let json = if is_gzip {
        let mut decoded = Vec::new();
        GzDecoder::new(body)
            .take(MAX_DECODED_BYTES + 1)
            .read_to_end(&mut decoded)
            .map_err(|error| ApiError::BadRequest(format!("invalid gzip body: {error}")))?;
        if decoded.len() as u64 > MAX_DECODED_BYTES {
            return Err(ApiError::TooLarge);
        }
        decoded
    } else {
        body.to_vec()
    };

    let invalid =
        |error: serde_json::Error| ApiError::BadRequest(format!("invalid report: {error}"));
    // A newer format may differ in shape, so name the format before blaming the JSON.
    let FormatOnly { format } = serde_json::from_slice(&json).map_err(invalid)?;
    if !supported(format) {
        return Err(unsupported_format(format));
    }
    let report: Report = serde_json::from_slice(&json).map_err(invalid)?;
    validate(&report).map_err(ApiError::BadRequest)?;
    Ok(report)
}

#[derive(Deserialize)]
struct FormatOnly {
    format: u32,
}

fn unsupported_format(format: u32) -> ApiError {
    ApiError::UnsupportedFormat(format!(
        "report format {format} is not supported, this server accepts format {FORMAT} only"
    ))
}

/// Architecture 6.3 limits. Ecosystems are not checked here: an unknown one only breaks its own source.
fn validate(report: &Report) -> Result<(), String> {
    if report.sources.len() > MAX_SOURCES {
        return Err(format!(
            "report has {} sources, the limit is {MAX_SOURCES}",
            report.sources.len()
        ));
    }
    let package_count: usize = report
        .sources
        .iter()
        .map(|source| source.packages.len())
        .sum();
    if package_count > MAX_PACKAGES {
        return Err(format!(
            "report has {package_count} packages, the limit is {MAX_PACKAGES}"
        ));
    }

    let host = &report.host;
    let texts = [
        ("agent_version", &report.agent_version),
        ("generated_at", &report.generated_at),
        ("host.hostname", &host.hostname),
        ("host.environment", &host.environment),
        ("host.arch", &host.arch),
        ("host.os.id", &host.os.id),
        ("host.os.version_id", &host.os.version_id),
        ("host.os.name", &host.os.name),
    ];
    for (field, value) in texts {
        check_len(value, MAX_TEXT_BYTES, || field.to_owned())?;
    }
    if let Some(kernel) = &host.kernel {
        for version in std::iter::once(&kernel.running).chain(&kernel.installed) {
            check_len(version, MAX_NAME_BYTES, || "host.kernel version".to_owned())?;
        }
    }
    for (i, error) in report.errors.iter().enumerate() {
        check_len(&error.message, MAX_TEXT_BYTES, || {
            format!("errors[{i}].message")
        })?;
    }

    for (i, source) in report.sources.iter().enumerate() {
        let at = |field: &str| format!("sources[{i}].{field}");
        if source.container.is_none() && source.kind == priscus_report::SourceKind::Container {
            return Err(format!(
                "{} is missing for a container source",
                at("container")
            ));
        }
        let texts = [
            ("ecosystem", Some(&source.ecosystem)),
            ("location", Some(&source.location)),
            ("read_from", Some(&source.read_from)),
            ("app", source.app.as_ref()),
            ("error", source.error.as_ref()),
        ];
        for (field, value) in texts {
            if let Some(value) = value {
                check_len(value, MAX_TEXT_BYTES, || at(field))?;
            }
        }
        if let Some(container) = &source.container {
            check_len(&container.name, MAX_NAME_BYTES, || at("container.name"))?;
            for (field, value) in [
                ("id", &container.id),
                ("image", &container.image),
                ("runtime", &container.runtime),
            ] {
                check_len(value, MAX_TEXT_BYTES, || at(&format!("container.{field}")))?;
            }
        }
        let channel = &source.channel;
        let channel_texts = [channel.lists_updated_at.as_ref(), channel.python.as_ref()]
            .into_iter()
            .flatten()
            .chain(channel.repos.iter().map(|repo| &repo.uri))
            .chain(channel.repos.iter().filter_map(|repo| repo.suite.as_ref()))
            .chain(channel.repos.iter().flat_map(|repo| &repo.components))
            .chain(
                channel
                    .os
                    .iter()
                    .flat_map(|os| [&os.id, &os.version_id, &os.name]),
            );
        for value in channel_texts {
            check_len(value, MAX_TEXT_BYTES, || at("channel"))?;
        }

        for (j, package) in source.packages.iter().enumerate() {
            let at = |field: &str| format!("sources[{i}].packages[{j}].{field}");
            check_len(&package.name, MAX_NAME_BYTES, || at("name"))?;
            check_len(&package.version, MAX_NAME_BYTES, || at("version"))?;
            for (field, value, limit) in [
                ("candidate", &package.candidate, MAX_NAME_BYTES),
                ("repo", &package.repo, MAX_TEXT_BYTES),
                ("arch", &package.arch, MAX_TEXT_BYTES),
            ] {
                if let Some(value) = value {
                    check_len(value, limit, || at(field))?;
                }
            }
        }
    }
    Ok(())
}

fn check_len(value: &str, limit: usize, field: impl FnOnce() -> String) -> Result<(), String> {
    if value.len() > limit {
        return Err(format!(
            "{} is {} bytes, the limit is {limit}",
            field(),
            value.len()
        ));
    }
    Ok(())
}
