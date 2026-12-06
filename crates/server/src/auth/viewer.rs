use rusqlite::{Connection, OptionalExtension, named_params};

/// The authenticated user, as far as host visibility goes. Only the auth extractor
/// (and later the alert engine) can construct one, so code without a `Viewer` cannot read host data.
pub struct Viewer {
    user_id: i64,
}

/// How a viewer stands to one host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Missing or not visible to the viewer; callers answer both with 404.
    Hidden,
    Visible,
    Owner,
}

impl Viewer {
    /// Bind `:viewer` to `user_id()`.
    pub const VISIBLE: &'static str = "(SELECT id FROM hosts WHERE access = 'public'
         UNION SELECT host_id FROM host_owners WHERE user_id = :viewer)";

    pub(crate) fn new(user_id: i64) -> Viewer {
        Viewer { user_id }
    }

    pub fn user_id(&self) -> i64 {
        self.user_id
    }

    pub fn owns(&self, conn: &Connection, host_id: i64) -> rusqlite::Result<bool> {
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM host_owners WHERE host_id = :host AND user_id = :viewer)",
            named_params! { ":host": host_id, ":viewer": self.user_id },
            |row| row.get(0),
        )
    }

    pub fn standing(&self, conn: &Connection, host_id: i64) -> rusqlite::Result<Standing> {
        let found = conn
            .query_row(
                &format!(
                    "SELECT h.id IN {visible},
                            EXISTS (SELECT 1 FROM host_owners WHERE host_id = h.id AND user_id = :viewer)
                     FROM hosts h
                     WHERE h.id = :host",
                    visible = Viewer::VISIBLE
                ),
                named_params! { ":host": host_id, ":viewer": self.user_id },
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?;
        Ok(match found {
            Some((_, true)) => Standing::Owner,
            Some((true, false)) => Standing::Visible,
            _ => Standing::Hidden,
        })
    }
}
