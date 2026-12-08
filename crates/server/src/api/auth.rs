use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::{OptionalExtension, named_params};
use serde::Deserialize;
use ts_rs::TS;

use super::error::ApiError;
use super::me::User;
use crate::AppState;
use crate::auth::{self, password, session};
use crate::client_ip;

const FREE_FAILURES: u32 = 5;
const FIRST_DELAY_SECS: i64 = 30;
const MAX_DELAY_SECS: i64 = 15 * 60;
const MAX_TRACKED_KEYS: usize = 1000;
/// The longest email address there can be (RFC 5321). Longer ones are refused before they
/// become a throttle key.
const MAX_EMAIL_BYTES: usize = 254;

/// Verified against when no password can match, so that a login takes as long for an unknown
/// email as for a known one.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    password::hash("a password nobody has").expect("hashing with fixed parameters succeeds")
});

struct Failures {
    count: u32,
    last_at: i64,
}

impl Failures {
    fn blocked_until(&self) -> i64 {
        let Some(extra) = self.count.checked_sub(FREE_FAILURES) else {
            return 0;
        };
        let delay = FIRST_DELAY_SECS.saturating_mul(1 << extra.min(10));
        self.last_at + delay.min(MAX_DELAY_SECS)
    }
}

/// A client holds a whole /64 of IPv6 addresses, so the network is what gets counted.
fn address_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into()),
        v4 => v4,
    }
}

/// In-memory failed-login counters per email and per client address. A restart forgets them,
/// which is acceptable against online guessing.
#[derive(Default)]
pub struct LoginThrottle {
    failures: Mutex<HashMap<String, Failures>>,
}

impl LoginThrottle {
    fn keys(email: &str, ip: Option<IpAddr>) -> Vec<String> {
        let mut keys = vec![format!("email:{}", email.to_lowercase())];
        keys.extend(ip.map(|ip| format!("ip:{}", address_key(ip))));
        keys
    }

    fn retry_after_secs(&self, keys: &[String], now: i64) -> Option<u64> {
        let failures = self.failures.lock().expect("throttle mutex poisoned");
        let blocked_until = keys
            .iter()
            .filter_map(|key| failures.get(key))
            .map(Failures::blocked_until)
            .max()?;
        u64::try_from(blocked_until - now)
            .ok()
            .filter(|secs| *secs > 0)
    }

    fn record_failure(&self, keys: &[String], now: i64) {
        let mut failures = self.failures.lock().expect("throttle mutex poisoned");
        if failures.len() > MAX_TRACKED_KEYS {
            failures.retain(|_, entry| entry.blocked_until() > now);
        }
        for key in keys {
            let entry = failures.entry(key.clone()).or_insert(Failures {
                count: 0,
                last_at: now,
            });
            entry.count += 1;
            entry.last_at = now;
        }
    }

    /// Only the email counter resets, so one valid login cannot wipe the address's history.
    fn clear_email(&self, email_key: &str) {
        self.failures
            .lock()
            .expect("throttle mutex poisoned")
            .remove(email_key);
    }
}

#[derive(Deserialize, TS)]
pub struct LoginRequest {
    email: String,
    password: String,
}

pub(super) fn session_cookie(state: &AppState, value: &str, max_age_secs: i64) -> HeaderValue {
    let secure = if state.config.is_https() {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}{secure}",
        state.config.cookie_name()
    );
    HeaderValue::from_str(&cookie).expect("cookie is built from base64url and ASCII")
}

pub async fn login(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(request): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    auth::check_csrf(&headers, &state.config)?;
    if request.email.len() > MAX_EMAIL_BYTES || request.password.len() > password::MAX_BYTES {
        return Err(ApiError::BadRequest("email or password is too long".into()));
    }
    let now = crate::now();
    let ip = connect_info.map(|Extension(ConnectInfo(peer))| {
        client_ip::resolve(peer.ip(), &headers, &state.config.trusted_proxies)
    });
    let keys = LoginThrottle::keys(&request.email, ip);
    if let Some(retry_after_secs) = state.login_throttle.retry_after_secs(&keys, now) {
        return Err(ApiError::RateLimited { retry_after_secs });
    }

    let email = request.email.clone();
    let found = state
        .db
        .read(move |conn| {
            conn.query_row(
                "SELECT id, email, name, is_admin, time_zone, password_hash
                 FROM users
                 WHERE email = :email AND disabled_at IS NULL",
                named_params! { ":email": email },
                |row| Ok((User::from_row(row)?, row.get::<_, Option<String>>(5)?)),
            )
            .optional()
        })
        .await?;
    let (user, hash) = match found {
        Some((user, Some(hash))) => (Some(user), hash),
        _ => (None, DUMMY_HASH.clone()),
    };
    let verified = verify_blocking(request.password, hash).await?;
    let user = user.filter(|_| verified);
    let Some(user) = user else {
        state.login_throttle.record_failure(&keys, now);
        return Err(ApiError::Unauthorized);
    };
    state.login_throttle.clear_email(&keys[0]);

    let user_id = user.id;
    let cookie = state
        .db
        .write(move |conn| session::create(conn, user_id, now))
        .await?;
    Ok(signed_in(&state, user, &cookie))
}

/// The user as JSON, with the new session cookie.
pub(super) fn signed_in(state: &AppState, user: User, cookie: &str) -> Response {
    let mut response = Json(user).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(state, cookie, session::LIFETIME_SECS),
    );
    response
}

// argon2 takes tens of milliseconds of CPU, which must not stall the async workers.
pub(super) async fn verify_blocking(password: String, hash: String) -> anyhow::Result<bool> {
    Ok(tokio::task::spawn_blocking(move || password::verify(&password, &hash)).await?)
}

pub(super) async fn hash_blocking(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || password::hash(&password)).await?
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::check_csrf(&headers, &state.config)?;
    if let Some(cookie) = auth::cookie_value(&headers, state.config.cookie_name()) {
        state
            .db
            .write(move |conn| session::delete(conn, &cookie))
            .await?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, session_cookie(&state, "", 0));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_starts_at_the_fifth_failure_and_caps_at_fifteen_minutes() {
        let throttle = LoginThrottle::default();
        let keys = LoginThrottle::keys("A@example.com", None);
        for _ in 0..4 {
            throttle.record_failure(&keys, 1000);
        }
        assert_eq!(throttle.retry_after_secs(&keys, 1000), None);
        throttle.record_failure(&keys, 1000);
        assert_eq!(throttle.retry_after_secs(&keys, 1000), Some(30));
        assert_eq!(
            throttle.retry_after_secs(&LoginThrottle::keys("a@example.com", None), 1010),
            Some(20)
        );
        for _ in 0..20 {
            throttle.record_failure(&keys, 1000);
        }
        assert_eq!(throttle.retry_after_secs(&keys, 1000), Some(900));
        assert_eq!(throttle.retry_after_secs(&keys, 1900), None);
    }

    #[test]
    fn an_ipv6_client_is_counted_per_64_network() {
        let keys = |ip: &str| LoginThrottle::keys("a@example.com", Some(ip.parse().unwrap()));
        assert_eq!(keys("2001:db8:0:1::5")[1], keys("2001:db8:0:1:ffff::9")[1]);
        assert_ne!(keys("2001:db8:0:1::5")[1], keys("2001:db8:0:2::5")[1]);
        assert_eq!(keys("192.0.2.1")[1], "ip:192.0.2.1");
    }
}
