use rusqlite::{Connection, OptionalExtension, named_params};

use super::token;

pub(crate) const LIFETIME_SECS: i64 = 30 * 24 * 3600;

/// Returns the cookie value; only its hash is stored.
pub fn create(conn: &Connection, user_id: i64, now: i64) -> rusqlite::Result<String> {
    let cookie = token::generate("");
    conn.execute(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at)
         VALUES (:hash, :user, :now, :expires)",
        named_params! {
            ":hash": token::hash(&cookie),
            ":user": user_id,
            ":now": now,
            ":expires": now + LIFETIME_SECS,
        },
    )?;
    Ok(cookie)
}

/// The user of a live session, whose expiry moves to 30 days from now. Disabled users have no session.
pub fn lookup(conn: &Connection, cookie: &str, now: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "UPDATE sessions SET expires_at = :expires
         WHERE token_hash = :hash
           AND expires_at > :now
           AND user_id IN (SELECT id FROM users WHERE disabled_at IS NULL)
         RETURNING user_id",
        named_params! {
            ":hash": token::hash(cookie),
            ":now": now,
            ":expires": now + LIFETIME_SECS,
        },
        |row| row.get(0),
    )
    .optional()
}

pub fn delete(conn: &Connection, cookie: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE token_hash = :hash",
        named_params! { ":hash": token::hash(cookie) },
    )?;
    Ok(())
}

/// Signs the user out everywhere except the session behind `keep_cookie`, if any.
pub fn delete_others(
    conn: &Connection,
    user_id: i64,
    keep_cookie: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE user_id = :user AND token_hash IS NOT :keep",
        named_params! { ":user": user_id, ":keep": keep_cookie.map(token::hash) },
    )?;
    Ok(())
}
