use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use http_body_util::BodyExt;
use priscus_server::auth::{create_user, password, token};
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::{AppState, app, now};
use rusqlite::named_params;
use serde_json::{Value, json};
use tower::ServiceExt;

const EMAIL: &str = "ada@example.com";
const PASSWORD: &str = "correct horse battery";

struct Fixture {
    app: Router,
    db: std::sync::Arc<Db>,
}

async fn fixture() -> Fixture {
    let db = Db::open_memory().unwrap();
    let hash = password::hash(PASSWORD).unwrap();
    db.write(move |conn| create_user(conn, EMAIL, "Ada", &hash, false, now()))
        .await
        .unwrap();
    let state = AppState::new(db.clone(), Config::default());
    Fixture {
        app: app(state),
        db,
    }
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get(path: &str) -> axum::http::request::Builder {
    Request::get(path)
}

async fn json_body(response: Response<Body>) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn login(app: &Router, password: &str) -> Response<Body> {
    app.clone()
        .oneshot(post(
            "/api/v1/auth/login",
            json!({ "email": EMAIL, "password": password }),
        ))
        .await
        .unwrap()
}

/// `name=value` of the Set-Cookie header, ready to send back.
fn cookie_pair(response: &Response<Body>) -> String {
    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    set_cookie.split(';').next().unwrap().to_owned()
}

#[tokio::test]
async fn login_sets_a_cookie_that_opens_me() {
    let Fixture { app, .. } = fixture().await;
    let response = login(&app, PASSWORD).await;
    assert_eq!(response.status(), StatusCode::OK);
    let set_cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(set_cookie.starts_with("priscus="), "{set_cookie}");
    assert!(
        set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict"),
        "{set_cookie}"
    );
    let cookie = cookie_pair(&response);

    let me = app
        .oneshot(
            get("/api/v1/me")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);
    let me = json_body(me).await;
    assert_eq!(
        (
            me["email"].as_str(),
            me["name"].as_str(),
            me["is_admin"].as_bool()
        ),
        (Some(EMAIL), Some("Ada"), Some(false))
    );
}

#[tokio::test]
async fn wrong_password_is_unauthorized() {
    let Fixture { app, .. } = fixture().await;
    let response = login(&app, "not the password").await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(response).await["error"]["code"], "unauthorized");
}

#[tokio::test]
async fn me_without_credentials_is_unauthorized() {
    let Fixture { app, .. } = fixture().await;
    let response = app
        .oneshot(get("/api/v1/me").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_invalidates_the_session() {
    let Fixture { app, .. } = fixture().await;
    let cookie = cookie_pair(&login(&app, PASSWORD).await);

    let logout = Request::post("/api/v1/auth/logout")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(logout).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let me = app
        .oneshot(
            get("/api/v1/me")
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn api_token_authenticates_but_host_token_does_not() {
    let Fixture { app, db } = fixture().await;
    let api_token = token::generate(token::USER_PREFIX);
    let host_token = token::generate(token::HOST_PREFIX);
    let hash = token::hash(&api_token);
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO user_tokens (user_id, purpose, token_hash, created_at)
             VALUES (1, 'api', :hash, :now)",
            named_params! { ":hash": hash, ":now": now() },
        )
    })
    .await
    .unwrap();

    let with = |bearer: &str| {
        get("/api/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(
        app.clone()
            .oneshot(with(&api_token))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.oneshot(with(&host_token)).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn login_from_a_foreign_origin_is_forbidden() {
    let Fixture { app, .. } = fixture().await;
    let request = Request::post("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::from(
            json!({ "email": EMAIL, "password": PASSWORD }).to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.oneshot(request).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn repeated_failures_are_rate_limited() {
    let Fixture { app, .. } = fixture().await;
    for _ in 0..5 {
        assert_eq!(login(&app, "nope").await.status(), StatusCode::UNAUTHORIZED);
    }
    let blocked = login(&app, PASSWORD).await;
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked.headers().contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn healthz_answers_ok() {
    let Fixture { app, .. } = fixture().await;
    let response = app
        .oneshot(get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "ok"
    );
}
