use rusqlite::{Connection, named_params};

/// The authenticated user, as far as host visibility goes. Only the auth extractor
/// (and later the alert engine) can construct one, so code without a `Viewer` cannot read host data.
pub struct Viewer {
    user_id: i64,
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
}
