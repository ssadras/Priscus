//! When digests go out, in the recipient's time zone (N2).

use jiff::Timestamp;
use jiff::civil::Weekday as CivilWeekday;
use jiff::tz::TimeZone;

use super::Timing;
use crate::config::{Digest, Weekday};

fn civil_weekday(weekday: Weekday) -> CivilWeekday {
    match weekday {
        Weekday::Mon => CivilWeekday::Monday,
        Weekday::Tue => CivilWeekday::Tuesday,
        Weekday::Wed => CivilWeekday::Wednesday,
        Weekday::Thu => CivilWeekday::Thursday,
        Weekday::Fri => CivilWeekday::Friday,
        Weekday::Sat => CivilWeekday::Saturday,
        Weekday::Sun => CivilWeekday::Sunday,
    }
}

/// The user's time zone; an unknown name falls back to UTC rather than blocking their mail.
pub(super) fn time_zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or_else(|error| {
        tracing::warn!(time_zone = name, %error, "unknown time zone, using UTC");
        TimeZone::UTC
    })
}

/// The first digest time after `after` (Unix seconds) for a `daily` or `weekly` rule: `digest.hour`
/// o'clock local time, on `digest.weekday` for weekly digests. `None` for immediate rules.
pub fn next_digest(after: i64, timing: Timing, zone: &TimeZone, digest: &Digest) -> Option<i64> {
    let weekday = match timing {
        Timing::Immediate => return None,
        Timing::Daily => None,
        Timing::Weekly => Some(civil_weekday(digest.weekday)),
    };
    let after = Timestamp::from_second(after)
        .ok()?
        .to_zoned_datetime(zone.clone());
    let mut date = after.date();
    // A wanted local time that falls in a DST gap resolves to the moment just after it.
    for _ in 0..=7 {
        if weekday.is_none_or(|wanted| date.weekday() == wanted) {
            let at = date
                .at(i8::try_from(digest.hour).ok()?, 0, 0, 0)
                .to_zoned_datetime(zone.clone())
                .ok()?;
            if at.timestamp() > after.timestamp() {
                return Some(at.timestamp().as_second());
            }
        }
        date = date.tomorrow().ok()?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_second()
    }

    #[test]
    fn n2_digests_follow_the_users_time_zone() {
        let digest = Digest::default();
        // (now, zone, timing, next digest); 2026-12-08 is a Tuesday.
        let cases = [
            (
                "2026-12-08T05:00:00Z",
                "UTC",
                Timing::Daily,
                "2026-12-08T08:00:00Z",
            ),
            (
                "2026-12-08T08:00:00Z",
                "UTC",
                Timing::Daily,
                "2026-12-09T08:00:00Z",
            ),
            (
                "2026-12-08T05:00:00Z",
                "Asia/Tokyo",
                Timing::Daily,
                "2026-12-08T23:00:00Z",
            ),
            (
                "2026-12-08T05:00:00Z",
                "America/New_York",
                Timing::Daily,
                "2026-12-08T13:00:00Z",
            ),
            (
                "2026-12-08T05:00:00Z",
                "UTC",
                Timing::Weekly,
                "2026-12-14T08:00:00Z",
            ),
            (
                "2026-12-08T05:00:00Z",
                "Asia/Tokyo",
                Timing::Weekly,
                "2026-12-13T23:00:00Z",
            ),
            // Summer time: New York is UTC-4 on 2026-07-06, so 08:00 local is 12:00 UTC.
            (
                "2026-07-05T00:00:00Z",
                "America/New_York",
                Timing::Weekly,
                "2026-07-06T12:00:00Z",
            ),
        ];
        for (now, zone, timing, want) in cases {
            let zone_name = zone;
            let zone = TimeZone::get(zone).unwrap();
            assert_eq!(
                next_digest(unix(now), timing, &zone, &digest),
                Some(unix(want)),
                "{now} in {zone_name}"
            );
        }
    }

    #[test]
    fn immediate_rules_have_no_digest_time() {
        assert_eq!(
            next_digest(0, Timing::Immediate, &TimeZone::UTC, &Digest::default()),
            None
        );
    }
}
