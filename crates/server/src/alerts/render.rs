//! Alert emails: one template pair for a single alert, one for digests grouped by host or package.

use std::collections::BTreeMap;

use askama::Template;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::matching::{Gap, GapKind};
use super::{AlertRule, Layout};

pub(super) struct Rendered {
    pub subject: String,
    pub text: String,
    pub html: String,
}

struct Group {
    title: String,
    url: String,
    lines: Vec<Line>,
}

struct Line {
    text: String,
    url: Option<String>,
}

#[derive(Template)]
#[template(path = "alert.txt")]
struct AlertText<'a> {
    headline: &'a str,
    rows: &'a [(&'static str, String)],
    link: &'a str,
    rule: &'a str,
    alerts_url: &'a str,
}

#[derive(Template)]
#[template(path = "alert.html")]
struct AlertHtml<'a> {
    headline: &'a str,
    rows: &'a [(&'static str, String)],
    link: &'a str,
    rule: &'a str,
    alerts_url: &'a str,
}

#[derive(Template)]
#[template(path = "digest.txt")]
struct DigestText<'a> {
    headline: &'a str,
    groups: &'a [Group],
    base_url: &'a str,
    rule: &'a str,
    alerts_url: &'a str,
}

#[derive(Template)]
#[template(path = "digest.html")]
struct DigestHtml<'a> {
    headline: &'a str,
    groups: &'a [Group],
    base_url: &'a str,
    rule: &'a str,
    alerts_url: &'a str,
}

/// Renders the gaps the rule's owner can still see. A lone gap gets the single-alert layout.
pub(super) fn render(
    rule: &AlertRule,
    gaps: &[Gap],
    public_url: &str,
    zone: &TimeZone,
) -> askama::Result<Rendered> {
    let base_url = public_url.trim_end_matches('/');
    let alerts_url = format!("{base_url}/alerts");
    match gaps {
        [gap] => render_single(rule, gap, base_url, &alerts_url, zone),
        _ => render_digest(rule, gaps, base_url, &alerts_url, zone),
    }
}

fn render_single(
    rule: &AlertRule,
    gap: &Gap,
    base_url: &str,
    alerts_url: &str,
    zone: &TimeZone,
) -> askama::Result<Rendered> {
    let host = gap.host_name.as_str();
    let (headline, rows, link) = match &gap.kind {
        GapKind::Drift {
            source_label,
            ecosystem,
            package,
            installed,
            latest,
            class,
        } => (
            format!("{package} on {host} is a {} behind", class.as_str()),
            vec![
                ("Host", host.to_owned()),
                ("Source", source_label.clone()),
                ("Package", package.clone()),
                ("Installed", installed.clone()),
                ("Latest", latest.clone().unwrap_or_else(|| "unknown".into())),
                ("Drift", class.as_str().to_owned()),
            ],
            format!("{base_url}/packages/{ecosystem}/{package}"),
        ),
        GapKind::Stale { last_report_at } => (
            format!("{host} has stopped reporting"),
            vec![
                ("Host", host.to_owned()),
                ("Last report", local_time(*last_report_at, zone)),
            ],
            format!("{base_url}/hosts/{}", gap.host_id),
        ),
    };
    let text = AlertText {
        headline: &headline,
        rows: &rows,
        link: &link,
        rule: &rule.name,
        alerts_url,
    }
    .render()?;
    let html = AlertHtml {
        headline: &headline,
        rows: &rows,
        link: &link,
        rule: &rule.name,
        alerts_url,
    }
    .render()?;
    Ok(Rendered {
        subject: format!("[Priscus] {headline}"),
        text,
        html,
    })
}

fn render_digest(
    rule: &AlertRule,
    gaps: &[Gap],
    base_url: &str,
    alerts_url: &str,
    zone: &TimeZone,
) -> askama::Result<Rendered> {
    let groups = group(rule.layout, gaps, base_url, zone);
    let count = gaps.len();
    let headline = format!(
        "{}: {count} new {}",
        rule.name,
        if count == 1 { "alert" } else { "alerts" }
    );
    let text = DigestText {
        headline: &headline,
        groups: &groups,
        base_url,
        rule: &rule.name,
        alerts_url,
    }
    .render()?;
    let html = DigestHtml {
        headline: &headline,
        groups: &groups,
        base_url,
        rule: &rule.name,
        alerts_url,
    }
    .render()?;
    Ok(Rendered {
        subject: format!("[Priscus] {headline}"),
        text,
        html,
    })
}

/// By host: one group per host, a line per package. By package: one group per package, a line
/// per host. Stale hosts are a group of their own when grouping by package.
fn group(layout: Layout, gaps: &[Gap], base_url: &str, zone: &TimeZone) -> Vec<Group> {
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for gap in gaps {
        let host = gap.host_name.as_str();
        let host_url = format!("{base_url}/hosts/{}", gap.host_id);
        let (key, title, url, line) = match (&gap.kind, layout) {
            (
                GapKind::Drift {
                    source_label,
                    ecosystem,
                    package,
                    installed,
                    latest,
                    class,
                },
                layout,
            ) => {
                let latest = latest.as_deref().unwrap_or("unknown");
                let package_url = format!("{base_url}/packages/{ecosystem}/{package}");
                let versions = format!(
                    "{installed} -> {latest} ({}) in {source_label}",
                    class.as_str()
                );
                match layout {
                    Layout::Host => (
                        host.to_owned(),
                        host.to_owned(),
                        host_url,
                        Line {
                            text: format!("{package} {versions}"),
                            url: Some(package_url),
                        },
                    ),
                    Layout::Package => (
                        format!("{ecosystem}:{package}"),
                        format!("{package} ({ecosystem})"),
                        package_url,
                        Line {
                            text: format!("{host}: {versions}"),
                            url: Some(host_url),
                        },
                    ),
                }
            }
            (GapKind::Stale { last_report_at }, layout) => {
                let text = format!("no report since {}", local_time(*last_report_at, zone));
                match layout {
                    Layout::Host => (
                        host.to_owned(),
                        host.to_owned(),
                        host_url,
                        Line { text, url: None },
                    ),
                    Layout::Package => (
                        // Sorts after every "ecosystem:package" key that starts with a letter.
                        "~stale".to_owned(),
                        "Stale hosts".to_owned(),
                        base_url.to_owned(),
                        Line {
                            text: format!("{host}: {text}"),
                            url: Some(host_url),
                        },
                    ),
                }
            }
        };
        groups
            .entry(key)
            .or_insert_with(|| Group {
                title,
                url,
                lines: Vec::new(),
            })
            .lines
            .push(line);
    }
    groups.into_values().collect()
}

fn local_time(unix_seconds: i64, zone: &TimeZone) -> String {
    Timestamp::from_second(unix_seconds)
        .map(|at| {
            at.to_zoned_datetime(zone.clone())
                .strftime("%Y-%m-%d %H:%M %Z")
                .to_string()
        })
        .unwrap_or_else(|_| "an unknown time".into())
}
