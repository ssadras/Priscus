//! A server over an in-memory database with users, hosts and reports seeded through the real code paths.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use priscus_server::auth::{Access, create_host, create_user, session, token};
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::{AppState, app, now};
use rusqlite::named_params;
use serde_json::{Value, json};
use tower::ServiceExt;

pub struct World {
    pub app: Router,
    pub db: Arc<Db>,
}

/// A user with a session cookie and a personal API token.
pub struct Account {
    pub id: i64,
    pub name: String,
    cookie: String,
    api_token: String,
}

pub struct Host {
    pub id: i64,
    pub name: String,
    pub token: String,
}

/// How a request proves who sends it.
#[derive(Clone, Copy)]
pub enum Auth<'a> {
    Session(&'a Account),
    ApiToken(&'a Account),
    Bearer(&'a str),
}

pub struct Reply {
    pub status: StatusCode,
    pub text: String,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|e| panic!("{e}: {}", self.text))
    }

    /// The body as JSON after asserting the status.
    pub fn ok(&self) -> Value {
        assert_eq!(self.status, StatusCode::OK, "{}", self.text);
        self.json()
    }
}

impl World {
    pub async fn new() -> World {
        let db = Db::open_memory().unwrap();
        let app = app(AppState::new(db.clone(), Config::default()));
        World { app, db }
    }

    pub async fn user(&self, name: &str) -> Account {
        let email = format!("{name}@example.com");
        let api_token = token::generate(token::USER_PREFIX);
        let hash = token::hash(&api_token);
        let name_owned = name.to_owned();
        let (id, cookie) = self
            .db
            .write(move |conn| {
                let id = create_user(conn, &email, &name_owned, "unused", false, now())?;
                conn.execute(
                    "INSERT INTO user_tokens (user_id, purpose, token_hash, created_at)
                     VALUES (:user, 'api', :hash, :now)",
                    named_params! { ":user": id, ":hash": hash, ":now": now() },
                )?;
                Ok((id, session::create(conn, id, now())?))
            })
            .await
            .unwrap();
        Account {
            id,
            name: name.to_owned(),
            cookie: format!("priscus={cookie}"),
            api_token,
        }
    }

    /// A host owned by `owners`, which must not be empty.
    pub async fn host(&self, name: &str, owners: &[&Account], access: Access) -> Host {
        let name_owned = name.to_owned();
        let owner_ids: Vec<i64> = owners.iter().map(|owner| owner.id).collect();
        let (id, token) = self
            .db
            .write(move |conn| {
                let (id, token) = create_host(conn, &name_owned, owner_ids[0], access, now())?;
                for owner in &owner_ids[1..] {
                    conn.execute(
                        "INSERT INTO host_owners (host_id, user_id) VALUES (:host, :user)",
                        named_params! { ":host": id, ":user": owner },
                    )?;
                }
                Ok((id, token))
            })
            .await
            .unwrap();
        Host {
            id,
            name: name.to_owned(),
            token,
        }
    }

    pub async fn send(
        &self,
        auth: Option<Auth<'_>>,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Reply {
        // The CSRF check wants the JSON content type on every state change, bodies or not.
        let mut request = Request::builder().uri(path);
        if method != Method::GET {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        request = request.method(method);
        match auth {
            Some(Auth::Session(account)) => {
                request = request.header(header::COOKIE, &account.cookie)
            }
            Some(Auth::ApiToken(account)) => {
                request = request.header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", account.api_token),
                );
            }
            Some(Auth::Bearer(bearer)) => {
                request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
            }
            None => {}
        }
        let body = match body {
            Some(body) => Body::from(body.to_string()),
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            text: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    pub async fn as_user(
        &self,
        account: &Account,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Reply {
        self.send(Some(Auth::Session(account)), method, path, body)
            .await
    }

    pub async fn get(&self, account: &Account, path: &str) -> Reply {
        self.as_user(account, Method::GET, path, None).await
    }

    /// Submits a report from the host's own token, as the agent does.
    pub async fn report(&self, host: &Host, sources: Vec<Value>) {
        let body = report_body(&host.name, "2026-12-06T10:00:00Z", sources);
        let reply = self
            .send(
                Some(Auth::Bearer(&host.token)),
                Method::POST,
                "/api/v1/reports",
                Some(body),
            )
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text);
    }
}

pub fn report_body(host_name: &str, generated_at: &str, sources: Vec<Value>) -> Value {
    json!({
        "format": 1,
        "agent_version": "0.1.0",
        "generated_at": generated_at,
        "host": {
            "hostname": format!("{host_name}.example.com"),
            "environment": "cloud",
            "arch": "amd64",
            "os": { "id": "debian", "version_id": "13", "name": "Debian GNU/Linux 13 (trixie)" },
            "reboot_required": false
        },
        "sources": sources,
        "errors": [],
    })
}

/// A Debian system source; each package is `(name, installed, candidate)`.
pub fn deb_source(packages: &[(&str, &str, &str)]) -> Value {
    json!({
        "kind": "system",
        "ecosystem": "deb",
        "location": "/",
        "read_from": "/var/lib/dpkg/status",
        "packages": packages
            .iter()
            .map(|(name, version, candidate)| json!({ "name": name, "version": version, "candidate": candidate }))
            .collect::<Vec<_>>(),
    })
}
