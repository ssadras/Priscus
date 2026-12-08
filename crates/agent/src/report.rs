use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use priscus_report::{FORMAT, Report};

use crate::config::Config;
use crate::root::Root;
use crate::{apps, containers, host, system};

pub fn build(config: &Config, root: &Root) -> Result<Report> {
    let mut sources = system::collect(root);
    sources.extend(apps::collect(
        root,
        &apps::discover::candidates(&config.apps, root),
    ));
    let (container_sources, container_error) = containers::collect(&config.containers);
    sources.extend(container_sources);
    Ok(Report {
        format: FORMAT,
        agent_version: env!("CARGO_PKG_VERSION").to_owned(),
        generated_at: rfc3339_utc(SystemTime::now()),
        host: host::collect(root, &config.environment)?,
        sources,
        errors: container_error.into_iter().collect(),
    })
}

pub fn rfc3339_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, time_of_day) = (secs / 86_400, secs % 86_400);
    // Civil-from-days (Howard Hinnant), shifted to start years in March.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (
        time_of_day / 3600,
        time_of_day % 3600 / 60,
        time_of_day % 60,
    );
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn formats_known_instants() {
        let cases = [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400 + 86_399, "2000-02-29T23:59:59Z"),
            (1_796_552_100, "2026-12-06T10:15:00Z"),
        ];
        for (secs, want) in cases {
            assert_eq!(rfc3339_utc(UNIX_EPOCH + Duration::from_secs(secs)), want);
        }
    }
}
