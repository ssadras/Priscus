use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::{Connection, OptionalExtension, named_params};
use sha2::{Digest, Sha256};

pub const USER_PREFIX: &str = "prs_u_";
pub const HOST_PREFIX: &str = "prs_h_";

const SECRET_BYTES: usize = 32;

/// 32 random bytes, base64url, after `prefix`. Session cookies use an empty prefix.
pub fn generate(prefix: &str) -> String {
    let mut secret = [0u8; SECRET_BYTES];
    getrandom::fill(&mut secret).expect("system random source is available");
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(secret))
}

/// Tokens carry 256 bits of entropy, so a fast hash is enough (architecture 12.1).
pub fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// The host a `prs_h_` token belongs to. A revoked host has no token hash and never matches.
pub fn host_for_token(conn: &Connection, token_hash: &[u8]) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM hosts WHERE token_hash = :hash",
        named_params! { ":hash": token_hash },
        |row| row.get(0),
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_have_prefix_length_and_differ() {
        let a = generate(USER_PREFIX);
        assert!(a.starts_with("prs_u_"));
        assert_eq!(a.len(), 6 + 43);
        assert_ne!(a, generate(USER_PREFIX));
        assert_eq!(hash(&a).len(), 32);
    }
}
