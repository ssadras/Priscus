//! Security headers, cookie flags, CSRF, request limits and the login throttle (architecture 12).

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, Response, StatusCode, header};
use http_body_util::BodyExt;
use priscus_server::api;
use priscus_server::auth::{create_user, password, session};
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::{AppState, app, now};
use serde_json::{Value, json};
use tower::ServiceExt;

const EMAIL: &str = "ada@example.com";
const PASSWORD: &str = "correct horse battery";

struct Fixture {
    app: Router,
    session_cookie: String,
}

async fn fixture(config: &str) -> Fixture {
    let db = Db::open_memory().unwrap();
    let hash = password::hash(PASSWORD).unwrap();
    let config = Config::parse(config).unwrap();
    let cookie_name = config.cookie_name();
    let session_value = db
        .write(move |conn| {
            let id = create_user(conn, EMAIL, "Ada", &hash, true, now())?;
            session::create(conn, id, now())
        })
        .await
        .unwrap();
    Fixture {
        app: app(AppState::new(db, config)),
        session_cookie: format!("{cookie_name}={session_value}"),
    }
}

fn json_request(method: Method, path: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
}

fn with_body(builder: axum::http::request::Builder, body: &Value) -> Request<Body> {
    builder.body(Body::from(body.to_string())).unwrap()
}

fn from_peer(mut request: Request<Body>, peer: &str) -> Request<Body> {
    let peer: SocketAddr = peer.parse().unwrap();
    request.extensions_mut().insert(ConnectInfo(peer));
    request
}

async fn send(app: &Router, request: Request<Body>) -> Response<Body> {
    app.clone().oneshot(request).await.unwrap()
}

fn login_as(email: &str, password: &str) -> Request<Body> {
    let body = json!({ "email": email, "password": password });
    with_body(json_request(Method::POST, "/api/v1/auth/login"), &body)
}

fn login_request(password: &str) -> Request<Body> {
    login_as(EMAIL, password)
}

#[tokio::test]
async fn every_response_carries_the_security_headers() {
    let Fixture { app, .. } = fixture("").await;
    for path in ["/healthz", "/api/v1/me", "/hosts/7", "/nothing/at/all"] {
        let response = send(&app, Request::get(path).body(Body::empty()).unwrap()).await;
        let headers = response.headers();
        for (name, want) in [
            ("x-content-type-options", "nosniff"),
            ("x-frame-options", "DENY"),
            ("referrer-policy", "no-referrer"),
            ("cross-origin-opener-policy", "same-origin"),
        ] {
            assert_eq!(headers[name], want, "{name} on {path}");
        }
        assert!(headers.contains_key("permissions-policy"), "{path}");
        assert!(
            headers[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
        assert!(
            !headers.contains_key(header::STRICT_TRANSPORT_SECURITY),
            "no HSTS over plain http: {path}"
        );
    }
}

#[tokio::test]
async fn api_answers_are_not_cached_and_load_nothing() {
    let Fixture { app, .. } = fixture("").await;
    let response = send(
        &app,
        Request::get("/api/v1/me").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        response.headers()[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; frame-ancestors 'none'"
    );
}

#[tokio::test]
async fn the_dashboard_policy_pins_framing_base_and_forms() {
    let Fixture { app, .. } = fixture("").await;
    let response = send(&app, Request::get("/").body(Body::empty()).unwrap()).await;
    let policy = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    for directive in [
        "frame-ancestors 'none'",
        "base-uri 'self'",
        "form-action 'self'",
    ] {
        assert!(policy.contains(directive), "{policy}");
    }
    let page = response.into_body().collect().await.unwrap().to_bytes();
    let page = String::from_utf8(page.to_vec()).unwrap();
    assert!(
        page.contains("script-src 'self' 'sha256-") && !page.contains("unsafe-inline"),
        "the page's own policy must allow scripts by hash only"
    );
}

#[tokio::test]
async fn https_deployments_send_hsts_and_a_host_cookie_marked_secure() {
    let Fixture { app, .. } = fixture("public_url = \"https://priscus.example.com\"").await;
    let response = send(&app, login_request(PASSWORD)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::STRICT_TRANSPORT_SECURITY],
        "max-age=31536000"
    );
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    for flag in [
        "__Host-priscus=",
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
    ] {
        assert!(cookie.contains(flag), "{flag} in {cookie}");
    }
    assert!(!cookie.contains("Domain"), "{cookie}");
}

#[tokio::test]
async fn http_deployments_use_a_plain_cookie_without_secure() {
    let Fixture { app, .. } = fixture("").await;
    let response = send(&app, login_request(PASSWORD)).await;
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(
        cookie.starts_with("priscus=") && !cookie.contains("Secure"),
        "{cookie}"
    );
}

/// A request with a valid session and a foreign `Origin` for every route that changes state.
#[tokio::test]
async fn csrf_every_state_changing_route_refuses_a_foreign_origin() {
    let Fixture {
        app,
        session_cookie,
        ..
    } = fixture("").await;
    let unauthenticated = [
        (
            "/api/v1/auth/login",
            json!({ "email": EMAIL, "password": "x" }),
        ),
        (
            "/api/v1/auth/invite/accept",
            json!({ "token": "t", "password": "a long enough password" }),
        ),
        (
            "/api/v1/auth/reset/confirm",
            json!({ "token": "t", "password": "a long enough password" }),
        ),
    ];
    let mut checked = 0;
    for (method, path) in api::routes() {
        if method == Method::GET || path == "/api/v1/reports" {
            continue;
        }
        let path = path.replace("{id}", "1");
        let body = unauthenticated
            .iter()
            .find(|(unauthenticated_path, _)| *unauthenticated_path == path)
            .map_or_else(|| json!({}), |(_, body)| body.clone());
        let request = |origin: Option<&str>| {
            let mut builder =
                json_request(method.clone(), &path).header(header::COOKIE, &session_cookie);
            if let Some(origin) = origin {
                builder = builder.header(header::ORIGIN, origin);
            }
            with_body(builder, &body)
        };
        let foreign = send(&app, request(Some("https://evil.example"))).await;
        assert_eq!(foreign.status(), StatusCode::FORBIDDEN, "{method} {path}");
        // Logging out would end the session the next routes use.
        if path != "/api/v1/auth/logout" {
            let same_origin = send(&app, request(Some("http://localhost:8443"))).await;
            assert_ne!(
                same_origin.status(),
                StatusCode::FORBIDDEN,
                "{method} {path}"
            );
        }
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} routes were walked");
}

#[tokio::test]
async fn csrf_a_state_change_must_be_json() {
    let Fixture {
        app,
        session_cookie,
        ..
    } = fixture("").await;
    let request = Request::post("/api/v1/me/tokens")
        .header(header::COOKIE, &session_cookie)
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(send(&app, request).await.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_long_query_string_is_refused() {
    let Fixture {
        app,
        session_cookie,
    } = fixture("").await;
    let get = |query_len: usize| {
        Request::get(format!("/api/v1/packages?q={}", "a".repeat(query_len)))
            .header(header::COOKIE, &session_cookie)
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(send(&app, get(100)).await.status(), StatusCode::OK);
    assert_eq!(
        send(&app, get(5000)).await.status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_large_json_body_is_refused_outside_reports() {
    let Fixture {
        app,
        session_cookie,
    } = fixture("").await;
    let body = json!({ "name": "x".repeat(100 << 10) });
    let request = with_body(
        json_request(Method::PATCH, "/api/v1/me").header(header::COOKIE, &session_cookie),
        &body,
    );
    assert_eq!(
        send(&app, request).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[tokio::test]
async fn an_overlong_email_or_password_is_refused_before_it_is_counted() {
    let Fixture { app, .. } = fixture("").await;
    for (email, password) in [
        ("a".repeat(300), "x".to_owned()),
        (EMAIL.to_owned(), "x".repeat(2000)),
    ] {
        let body = json!({ "email": email, "password": password });
        let request = with_body(json_request(Method::POST, "/api/v1/auth/login"), &body);
        assert_eq!(send(&app, request).await.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn a_deeply_nested_report_is_a_bad_request_not_a_crash() {
    let db = Db::open_memory().unwrap();
    let host_token = db
        .write(|conn| {
            let owner = create_user(conn, EMAIL, "Ada", "unused", false, now())?;
            priscus_server::auth::create_host(
                conn,
                "web-01",
                owner,
                priscus_server::auth::Access::Owned,
                now(),
            )
            .map(|(_, token)| token)
        })
        .await
        .unwrap();
    let app = app(AppState::new(db, Config::default()));
    let depth = 100_000;
    let nested = format!(
        "{{\"format\":1,\"x\":{}{}}}",
        "[".repeat(depth),
        "]".repeat(depth)
    );
    let request = Request::post("/api/v1/reports")
        .header(header::AUTHORIZATION, format!("Bearer {host_token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(nested))
        .unwrap();
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(
        String::from_utf8_lossy(&body).contains("invalid report"),
        "{body:?}"
    );
}

#[tokio::test]
async fn a_host_that_reports_in_a_tight_loop_is_slowed_down() {
    let db = Db::open_memory().unwrap();
    let host_token = db
        .write(|conn| {
            let owner = create_user(conn, EMAIL, "Ada", "unused", false, now())?;
            priscus_server::auth::create_host(
                conn,
                "web-01",
                owner,
                priscus_server::auth::Access::Owned,
                now(),
            )
            .map(|(_, token)| token)
        })
        .await
        .unwrap();
    let app = app(AppState::new(db, Config::default()));
    let mut statuses = Vec::new();
    for _ in 0..12 {
        let request = Request::post("/api/v1/reports")
            .header(header::AUTHORIZATION, format!("Bearer {host_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let response = send(&app, request).await;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            assert!(response.headers().contains_key(header::RETRY_AFTER));
        }
        statuses.push(response.status());
    }
    let limited = statuses
        .iter()
        .filter(|status| **status == StatusCode::TOO_MANY_REQUESTS)
        .count();
    assert_eq!(limited, 2, "{statuses:?}");
    assert!(statuses[..10].iter().all(|s| *s == StatusCode::BAD_REQUEST));
}

/// A login that fails, from `peer`, with the given `X-Forwarded-For`.
async fn failed_login(app: &Router, email: &str, peer: &str, forwarded: &str) -> StatusCode {
    let mut request = login_as(email, "not the password");
    request
        .headers_mut()
        .insert("x-forwarded-for", forwarded.parse().unwrap());
    send(app, from_peer(request, peer)).await.status()
}

#[tokio::test]
async fn the_throttle_ignores_forwarding_headers_from_an_untrusted_peer() {
    let Fixture { app, .. } = fixture("").await;
    for i in 0..5 {
        let forged = format!("198.51.100.{i}");
        let email = format!("nobody{i}@example.com");
        let status = failed_login(&app, &email, "203.0.113.7:4000", &forged).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let status = failed_login(
        &app,
        "other@example.com",
        "203.0.113.7:4001",
        "198.51.100.99",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "one client, one counter"
    );
}

#[tokio::test]
async fn the_throttle_tells_clients_behind_a_trusted_proxy_apart() {
    let Fixture { app, .. } = fixture("trusted_proxies = [\"10.0.0.0/8\"]").await;
    let proxy = "10.0.0.1:4000";
    for i in 0..5 {
        let email = format!("nobody{i}@example.com");
        // The client prepends a forged address; the proxy appends the real one.
        let status = failed_login(&app, &email, proxy, "1.2.3.4, 198.51.100.1").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let status = failed_login(&app, "other@example.com", proxy, "9.9.9.9, 198.51.100.1").await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "same client, whatever it forges"
    );

    let mut other_client = login_request(PASSWORD);
    other_client
        .headers_mut()
        .insert("x-forwarded-for", "198.51.100.2".parse().unwrap());
    let response = send(&app, from_peer(other_client, proxy)).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "another client is not affected"
    );
}

#[tokio::test]
async fn the_throttle_protects_an_account_from_guessing_across_addresses() {
    let Fixture { app, .. } = fixture("trusted_proxies = [\"10.0.0.1\"]").await;
    for i in 0..5 {
        let client = format!("198.51.100.{i}");
        let status = failed_login(&app, EMAIL, "10.0.0.1:4000", &client).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let mut fresh_address = login_request(PASSWORD);
    fresh_address
        .headers_mut()
        .insert("x-forwarded-for", "198.51.100.200".parse().unwrap());
    let response = send(&app, from_peer(fresh_address, "10.0.0.1:4000")).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}
