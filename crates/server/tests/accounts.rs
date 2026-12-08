//! Personal API tokens, profile changes, host token rotation, user administration, invites and resets.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{Account, Auth, World, deb_source, report_body};
use http_body_util::BodyExt;
use priscus_server::auth::{Access, password};
use priscus_server::now;
use rusqlite::named_params;
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";
const NEW_PASSWORD: &str = "another long passphrase";

async fn admin(world: &World, name: &str) -> Account {
    let account = world.user(name).await;
    let id = account.id;
    world
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE users SET is_admin = 1 WHERE id = :id",
                named_params! { ":id": id },
            )
        })
        .await
        .unwrap();
    account
}

async fn set_password(world: &World, account: &Account, password: &str) {
    let hash = password::hash(password).unwrap();
    let id = account.id;
    world
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE users SET password_hash = :hash WHERE id = :id",
                named_params! { ":hash": hash, ":id": id },
            )
        })
        .await
        .unwrap();
}

struct Raw {
    status: StatusCode,
    body: Value,
    /// `name=value` of the Set-Cookie header.
    cookie: Option<String>,
}

/// A request that carries an arbitrary cookie, for sessions the test account does not own.
async fn raw(world: &World, cookie: Option<&str>, method: Method, path: &str, body: Value) -> Raw {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let response = world
        .app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let cookie = response.headers().get(header::SET_COOKIE).map(|value| {
        value
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    });
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Raw {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        cookie,
    }
}

async fn login(world: &World, email: &str, password: &str) -> Raw {
    let body = json!({ "email": email, "password": password });
    raw(world, None, Method::POST, "/api/v1/auth/login", body).await
}

/// The token at the end of an invite or reset link.
fn link_token(link: &str) -> &str {
    link.rsplit('/').next().unwrap()
}

async fn send(
    world: &World,
    auth: Auth<'_>,
    method: Method,
    path: &str,
    body: Value,
) -> StatusCode {
    world
        .send(Some(auth), method, path, Some(body))
        .await
        .status
}

#[tokio::test]
async fn a_personal_token_authenticates_until_deleted() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let created = world
        .as_user(
            &ada,
            Method::POST,
            "/api/v1/me/tokens",
            Some(json!({ "name": "laptop" })),
        )
        .await
        .ok();
    let secret = created["token"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("prs_u_"));

    let me = world
        .send(Some(Auth::Bearer(&secret)), Method::GET, "/api/v1/me", None)
        .await;
    assert_eq!(me.ok()["email"], "ada@example.com");

    let listed = world.get(&ada, "/api/v1/me/tokens").await;
    assert!(
        !listed.text.contains(&secret),
        "the secret is shown once only"
    );
    let laptop = listed
        .json()
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "laptop")
        .cloned()
        .unwrap();
    assert!(laptop["last_used_at"].is_string());

    let path = format!("/api/v1/me/tokens/{}", laptop["id"]);
    let deleted = world.as_user(&ada, Method::DELETE, &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let refused = world
        .send(Some(Auth::Bearer(&secret)), Method::GET, "/api/v1/me", None)
        .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tokens_belong_to_their_user_and_cannot_mint_tokens() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let bob = world.user("bob").await;
    let created = world
        .as_user(
            &ada,
            Method::POST,
            "/api/v1/me/tokens",
            Some(json!({ "name": "ci" })),
        )
        .await
        .ok();
    let path = format!("/api/v1/me/tokens/{}", created["id"]);
    let stolen = world.as_user(&bob, Method::DELETE, &path, None).await;
    assert_eq!(stolen.status, StatusCode::NOT_FOUND);
    let minted = send(
        &world,
        Auth::ApiToken(&ada),
        Method::POST,
        "/api/v1/me/tokens",
        json!({ "name": "more" }),
    )
    .await;
    assert_eq!(minted, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn patch_me_changes_name_and_time_zone_and_rejects_unknown_zones() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let changed = world
        .as_user(
            &ada,
            Method::PATCH,
            "/api/v1/me",
            Some(json!({ "name": "Ada L.", "time_zone": "Europe/Berlin" })),
        )
        .await
        .ok();
    assert_ne!(changed["name"], ada.name);
    assert_eq!(changed["name"], "Ada L.");
    assert_eq!(changed["time_zone"], "Europe/Berlin");
    let bad = world
        .as_user(
            &ada,
            Method::PATCH,
            "/api/v1/me",
            Some(json!({ "time_zone": "Mars/Olympus" })),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.text);
}

#[tokio::test]
async fn changing_the_password_signs_out_the_other_sessions() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    set_password(&world, &ada, PASSWORD).await;
    let other = login(&world, "ada@example.com", PASSWORD)
        .await
        .cookie
        .unwrap();

    let wrong = json!({ "password": NEW_PASSWORD, "current_password": "not it at all" });
    let refused = world
        .as_user(&ada, Method::PATCH, "/api/v1/me", Some(wrong))
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let still_in = raw(&world, Some(&other), Method::GET, "/api/v1/me", json!({})).await;
    assert_eq!(still_in.status, StatusCode::OK);

    let right = json!({ "password": NEW_PASSWORD, "current_password": PASSWORD });
    world
        .as_user(&ada, Method::PATCH, "/api/v1/me", Some(right))
        .await
        .ok();
    let signed_out = raw(&world, Some(&other), Method::GET, "/api/v1/me", json!({})).await;
    assert_eq!(signed_out.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        world.get(&ada, "/api/v1/me").await.status,
        StatusCode::OK,
        "this session stays"
    );
    assert_eq!(
        login(&world, "ada@example.com", PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&world, "ada@example.com", NEW_PASSWORD).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn rotating_a_host_token_retires_the_old_one_and_revoking_ends_the_new_one() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let bob = world.user("bob").await;
    let host = world.host("web-1", &[&ada], Access::Public).await;
    // Reports must be newer than the last one, so each call gets its own minute.
    let host_name = host.name.as_str();
    let report = |token: String, minute: u8| {
        let world = &world;
        async move {
            let body = report_body(
                host_name,
                &format!("2026-12-06T10:0{minute}:00Z"),
                vec![deb_source(&[("curl", "1.0", "1.0")])],
            );
            world
                .send(
                    Some(Auth::Bearer(&token)),
                    Method::POST,
                    "/api/v1/reports",
                    Some(body),
                )
                .await
                .status
        }
    };
    world
        .report(&host, vec![deb_source(&[("curl", "1.0", "1.0")])])
        .await;

    let path = format!("/api/v1/hosts/{}/token", host.id);
    let by_bob = world.as_user(&bob, Method::POST, &path, None).await;
    assert_eq!(by_bob.status, StatusCode::FORBIDDEN);

    let rotated = world.as_user(&ada, Method::POST, &path, None).await.ok();
    let new_token = rotated["token"].as_str().unwrap().to_owned();
    assert!(
        rotated["install_command"]
            .as_str()
            .unwrap()
            .contains(&new_token)
    );
    assert_eq!(
        report(host.token.clone(), 2).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(report(new_token.clone(), 3).await, StatusCode::OK);

    let revoked = world.as_user(&ada, Method::DELETE, &path, None).await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    assert_eq!(report(new_token, 4).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_invited_user_sets_a_password_once_and_is_signed_in() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let body = json!({ "email": "Eve@Example.com", "name": "Eve", "is_admin": false });
    let invitation = world
        .as_user(&root, Method::POST, "/api/v1/admin/users", Some(body))
        .await
        .ok();
    assert_eq!(invitation["user"]["invite_pending"], true);
    let link = invitation["link"].as_str().unwrap();
    assert!(link.starts_with("http://localhost:8443/invite/"), "{link}");
    let token = link_token(link);

    let early = login(&world, "eve@example.com", NEW_PASSWORD).await;
    assert_eq!(early.status, StatusCode::UNAUTHORIZED);
    let details = world
        .send(
            None,
            Method::GET,
            &format!("/api/v1/auth/invite/{token}"),
            None,
        )
        .await
        .ok();
    assert_eq!(
        details,
        json!({ "email": "Eve@Example.com", "name": "Eve" })
    );

    let accept = json!({ "token": token, "password": NEW_PASSWORD });
    let accepted = raw(
        &world,
        None,
        Method::POST,
        "/api/v1/auth/invite/accept",
        accept.clone(),
    )
    .await;
    assert_eq!(accepted.status, StatusCode::OK);
    let me = raw(
        &world,
        accepted.cookie.as_deref(),
        Method::GET,
        "/api/v1/me",
        json!({}),
    )
    .await;
    assert_eq!(me.body["name"], "Eve");
    assert_eq!(
        login(&world, "eve@example.com", NEW_PASSWORD).await.status,
        StatusCode::OK
    );

    let again = raw(
        &world,
        None,
        Method::POST,
        "/api/v1/auth/invite/accept",
        accept,
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn expired_links_and_short_passwords_are_refused() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let body = json!({ "email": "eve@example.com", "name": "Eve", "is_admin": false });
    let invitation = world
        .as_user(&root, Method::POST, "/api/v1/admin/users", Some(body))
        .await
        .ok();
    let token = link_token(invitation["link"].as_str().unwrap());

    let short = json!({ "token": token, "password": "too short" });
    let refused = raw(
        &world,
        None,
        Method::POST,
        "/api/v1/auth/invite/accept",
        short,
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);

    world
        .db
        .write(|conn| {
            conn.execute(
                "UPDATE user_tokens SET expires_at = :past",
                named_params! { ":past": now() - 1 },
            )
        })
        .await
        .unwrap();
    let path = format!("/api/v1/auth/invite/{token}");
    assert_eq!(
        world.send(None, Method::GET, &path, None).await.status,
        StatusCode::NOT_FOUND
    );
    let late = json!({ "token": token, "password": NEW_PASSWORD });
    let expired = raw(
        &world,
        None,
        Method::POST,
        "/api/v1/auth/invite/accept",
        late,
    )
    .await;
    assert_eq!(expired.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_reset_link_sets_a_new_password_and_signs_out_every_session() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let ada = world.user("ada").await;
    set_password(&world, &ada, PASSWORD).await;

    let reset_path = format!("/api/v1/admin/users/{}/reset", ada.id);
    let reset = world
        .as_user(&root, Method::POST, &reset_path, None)
        .await
        .ok();
    let link = reset["link"].as_str().unwrap();
    assert!(link.starts_with("http://localhost:8443/reset/"), "{link}");

    let confirm = json!({ "token": link_token(link), "password": NEW_PASSWORD });
    let confirmed = raw(
        &world,
        None,
        Method::POST,
        "/api/v1/auth/reset/confirm",
        confirm.clone(),
    )
    .await;
    assert_eq!(confirmed.status, StatusCode::OK);
    assert_eq!(
        world.get(&ada, "/api/v1/me").await.status,
        StatusCode::UNAUTHORIZED,
        "old sessions end"
    );
    let fresh = raw(
        &world,
        confirmed.cookie.as_deref(),
        Method::GET,
        "/api/v1/me",
        json!({}),
    )
    .await;
    assert_eq!(fresh.status, StatusCode::OK);
    assert_eq!(
        login(&world, "ada@example.com", NEW_PASSWORD).await.status,
        StatusCode::OK
    );

    let again = raw(
        &world,
        None,
        Method::POST,
        "/api/v1/auth/reset/confirm",
        confirm,
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn disabling_a_user_ends_their_sessions_and_tokens_and_enabling_restores_access() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let ada = world.user("ada").await;
    set_password(&world, &ada, PASSWORD).await;

    let path = format!("/api/v1/admin/users/{}", ada.id);
    let disabled = world
        .as_user(
            &root,
            Method::PATCH,
            &path,
            Some(json!({ "disabled": true })),
        )
        .await
        .ok();
    assert_eq!(disabled["disabled"], true);
    assert_eq!(
        world.get(&ada, "/api/v1/me").await.status,
        StatusCode::UNAUTHORIZED
    );
    let by_token = world
        .send(Some(Auth::ApiToken(&ada)), Method::GET, "/api/v1/me", None)
        .await;
    assert_eq!(by_token.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        login(&world, "ada@example.com", PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );

    world
        .as_user(
            &root,
            Method::PATCH,
            &path,
            Some(json!({ "disabled": false })),
        )
        .await
        .ok();
    assert_eq!(
        login(&world, "ada@example.com", PASSWORD).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn admins_cannot_disable_demote_or_delete_themselves() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let path = format!("/api/v1/admin/users/{}", root.id);
    for body in [json!({ "disabled": true }), json!({ "is_admin": false })] {
        let reply = world.as_user(&root, Method::PATCH, &path, Some(body)).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.text);
    }
    assert_eq!(
        world
            .as_user(&root, Method::DELETE, &path, None)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn deleting_the_sole_owner_names_the_hosts_unless_a_successor_takes_over() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let bob = world.user("bob").await;
    let carol = world.user("carol").await;
    let shared = world
        .host("shared-box", &[&bob, &carol], Access::Owned)
        .await;
    let alone = world.host("bobs-box", &[&bob], Access::Owned).await;
    let path = format!("/api/v1/admin/users/{}", bob.id);

    let conflict = world.as_user(&root, Method::DELETE, &path, None).await;
    assert_eq!(conflict.status, StatusCode::CONFLICT, "{}", conflict.text);
    assert!(conflict.text.contains("bobs-box"), "{}", conflict.text);
    assert!(!conflict.text.contains("shared-box"), "{}", conflict.text);

    let unknown = world
        .as_user(
            &root,
            Method::DELETE,
            &format!("{path}?successor=9999"),
            None,
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);

    let moved = world
        .as_user(
            &root,
            Method::DELETE,
            &format!("{path}?successor={}", carol.id),
            None,
        )
        .await;
    assert_eq!(moved.status, StatusCode::NO_CONTENT, "{}", moved.text);
    for host in [&alone, &shared] {
        let reply = world
            .get(&carol, &format!("/api/v1/hosts/{}", host.id))
            .await
            .ok();
        assert_eq!(
            reply["owners"],
            json!([{ "id": carol.id, "name": "carol" }])
        );
    }
    assert_eq!(
        world.get(&bob, "/api/v1/me").await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn orphan_hosts_are_listed_by_name_and_can_be_given_owners() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let bob = world.user("bob").await;
    let orphan = world.host("lost-box", &[&bob], Access::Owned).await;
    let owned = world.host("owned-box", &[&bob], Access::Owned).await;
    let orphan_id = orphan.id;
    world
        .db
        .write(move |conn| {
            conn.execute(
                "DELETE FROM host_owners WHERE host_id = :host",
                named_params! { ":host": orphan_id },
            )
        })
        .await
        .unwrap();

    let listed = world.get(&root, "/api/v1/admin/orphan-hosts").await.ok();
    assert_eq!(listed, json!([{ "id": orphan.id, "name": "lost-box" }]));

    let not_orphan = format!("/api/v1/admin/hosts/{}/owners", owned.id);
    let refused = world
        .as_user(
            &root,
            Method::PUT,
            &not_orphan,
            Some(json!({ "owners": [root.id] })),
        )
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);

    let path = format!("/api/v1/admin/hosts/{}/owners", orphan.id);
    let none = world
        .as_user(&root, Method::PUT, &path, Some(json!({ "owners": [] })))
        .await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let assigned = world
        .as_user(
            &root,
            Method::PUT,
            &path,
            Some(json!({ "owners": [bob.id] })),
        )
        .await;
    assert_eq!(assigned.status, StatusCode::NO_CONTENT);
    assert_eq!(
        world.get(&root, "/api/v1/admin/orphan-hosts").await.ok(),
        json!([])
    );
    assert_eq!(
        world
            .get(&bob, &format!("/api/v1/hosts/{}", orphan.id))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn admin_endpoints_show_no_host_data_and_refuse_everyone_else() {
    let world = World::new().await;
    let root = admin(&world, "root").await;
    let bob = world.user("bob").await;
    world.host("private-box", &[&bob], Access::Owned).await;

    for path in ["/api/v1/admin/users", "/api/v1/admin/orphan-hosts"] {
        let reply = world.get(&root, path).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(
            !reply.text.contains("private-box"),
            "{path}: {}",
            reply.text
        );
        assert_eq!(
            world.get(&bob, path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
        let by_token = world
            .send(Some(Auth::ApiToken(&root)), Method::GET, path, None)
            .await;
        assert_eq!(
            by_token.status,
            StatusCode::FORBIDDEN,
            "{path} with a token"
        );
    }
    let hidden = world.get(&root, &format!("/api/v1/hosts/{}", 1)).await;
    assert_eq!(
        hidden.status,
        StatusCode::NOT_FOUND,
        "admins get no visibility bypass"
    );
}
