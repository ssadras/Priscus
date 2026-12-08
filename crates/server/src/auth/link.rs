//! Invite and reset links: single-use tokens in `user_tokens`, stored hashed.

use rusqlite::{Connection, OptionalExtension, named_params};

use super::token;
use crate::config::Config;

const INVITE_LIFETIME_SECS: i64 = 72 * 3600;
const RESET_LIFETIME_SECS: i64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Invite,
    Reset,
}

impl Purpose {
    fn as_str(self) -> &'static str {
        match self {
            Purpose::Invite => "invite",
            Purpose::Reset => "reset",
        }
    }

    fn lifetime_secs(self) -> i64 {
        match self {
            Purpose::Invite => INVITE_LIFETIME_SECS,
            Purpose::Reset => RESET_LIFETIME_SECS,
        }
    }
}

/// A new link token for the user. Earlier links of the same purpose stop working.
/// The token is not stored and cannot be shown again.
pub fn issue(
    conn: &Connection,
    user_id: i64,
    purpose: Purpose,
    now: i64,
) -> rusqlite::Result<String> {
    conn.execute(
        "DELETE FROM user_tokens WHERE user_id = :user AND purpose = :purpose",
        named_params! { ":user": user_id, ":purpose": purpose.as_str() },
    )?;
    let link_token = token::generate("");
    conn.execute(
        "INSERT INTO user_tokens (user_id, purpose, token_hash, created_at, expires_at)
         VALUES (:user, :purpose, :hash, :now, :expires)",
        named_params! {
            ":user": user_id,
            ":purpose": purpose.as_str(),
            ":hash": token::hash(&link_token),
            ":now": now,
            ":expires": now + purpose.lifetime_secs(),
        },
    )?;
    Ok(link_token)
}

pub fn url(config: &Config, purpose: Purpose, link_token: &str) -> String {
    format!(
        "{}/{}/{link_token}",
        config.public_url.trim_end_matches('/'),
        purpose.as_str()
    )
}

/// The user a live link belongs to, without using the link up.
pub fn peek(
    conn: &Connection,
    link_token: &str,
    purpose: Purpose,
    now: i64,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT t.user_id
         FROM user_tokens t
         JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = :hash AND t.purpose = :purpose
           AND t.expires_at > :now AND u.disabled_at IS NULL",
        named_params! { ":hash": token::hash(link_token), ":purpose": purpose.as_str(), ":now": now },
        |row| row.get(0),
    )
    .optional()
}

/// Uses the link up and returns its user, or `None` when it is unknown, expired or spent.
pub fn consume(
    conn: &Connection,
    link_token: &str,
    purpose: Purpose,
    now: i64,
) -> rusqlite::Result<Option<i64>> {
    let Some(user_id) = peek(conn, link_token, purpose, now)? else {
        return Ok(None);
    };
    conn.execute(
        "DELETE FROM user_tokens WHERE token_hash = :hash",
        named_params! { ":hash": token::hash(link_token) },
    )?;
    Ok(Some(user_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::create_user;
    use crate::db::Db;

    #[tokio::test]
    async fn a_link_works_once_and_not_after_it_expires() {
        let db = Db::open_memory().unwrap();
        db.write(|conn| {
            let user = create_user(conn, "a@example.com", "A", "hash", false, 0)?;
            let reset = issue(conn, user, Purpose::Reset, 0)?;
            assert_eq!(consume(conn, &reset, Purpose::Invite, 1)?, None);
            assert_eq!(consume(conn, &reset, Purpose::Reset, 1)?, Some(user));
            assert_eq!(consume(conn, &reset, Purpose::Reset, 1)?, None);

            let late = issue(conn, user, Purpose::Reset, 0)?;
            assert_eq!(
                consume(conn, &late, Purpose::Reset, RESET_LIFETIME_SECS)?,
                None
            );
            let invite = issue(conn, user, Purpose::Invite, 0)?;
            assert_eq!(
                peek(conn, &invite, Purpose::Invite, RESET_LIFETIME_SECS)?,
                Some(user)
            );
            Ok(())
        })
        .await
        .unwrap();
    }
}
