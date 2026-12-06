use rusqlite::Row;
use serde::Serialize;
use ts_rs::TS;

use crate::ecosystem::Drift;

/// Installed rows per drift class. `patch`, `minor` and `major` hold counted rows only (D3).
#[derive(Debug, Default, Clone, Copy, Serialize, TS)]
pub struct Counts {
    pub current: i64,
    pub patch: i64,
    pub minor: i64,
    pub major: i64,
    pub unknown: i64,
}

impl Counts {
    /// Reads five consecutive columns in the order `current, patch, minor, major, unknown`.
    pub(super) fn from_row(row: &Row, first_column: usize) -> rusqlite::Result<Counts> {
        Ok(Counts {
            current: row.get(first_column)?,
            patch: row.get(first_column + 1)?,
            minor: row.get(first_column + 2)?,
            major: row.get(first_column + 3)?,
            unknown: row.get(first_column + 4)?,
        })
    }

    pub(super) fn add(&mut self, other: &Counts) {
        self.current += other.current;
        self.patch += other.patch;
        self.minor += other.minor;
        self.major += other.major;
        self.unknown += other.unknown;
    }

    pub(super) fn add_row(&mut self, drift: Drift, counted: bool) {
        let class = match drift {
            Drift::Current => &mut self.current,
            Drift::Unknown => &mut self.unknown,
            Drift::Patch if counted => &mut self.patch,
            Drift::Minor if counted => &mut self.minor,
            Drift::Major if counted => &mut self.major,
            Drift::Patch | Drift::Minor | Drift::Major => return,
        };
        *class += 1;
    }

    /// The most severe counted class. Without any, `current`, unless every classified row is `unknown`.
    pub(super) fn worst(&self) -> Drift {
        if self.major > 0 {
            Drift::Major
        } else if self.minor > 0 {
            Drift::Minor
        } else if self.patch > 0 {
            Drift::Patch
        } else if self.unknown > 0 && self.current == 0 {
            Drift::Unknown
        } else {
            Drift::Current
        }
    }
}

/// Unix seconds as the RFC 3339 UTC strings of the API (architecture 10.1).
pub(super) fn rfc3339(unix_secs: i64) -> String {
    jiff::Timestamp::from_second(unix_secs)
        .expect("stored times are within the supported calendar range")
        .to_string()
}
