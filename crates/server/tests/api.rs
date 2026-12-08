mod common;

use std::time::Instant;

use axum::http::{Method, StatusCode};
use common::{Account, Auth, Host, World, deb_source};
use priscus_server::auth::Access;
use priscus_server::drift::{self, Scope};
use priscus_server::now;
use rusqlite::named_params;
use serde_json::{Value, json};

struct Seeded {
    world: World,
    ada: Account,
    bob: Account,
    web_01: Host,
}

fn app_source(ecosystem: &str, location: &str, packages: &[(&str, &str)]) -> Value {
    json!({
        "kind": "app",
        "ecosystem": ecosystem,
        "location": location,
        "app": "/srv/blog",
        "read_from": location,
        "packages": packages
            .iter()
            .map(|(name, version)| json!({ "name": name, "version": version }))
            .collect::<Vec<_>>(),
    })
}

/// A registry answer for `package`, with versions given as `(version, released_at)`.
async fn seed_upstream(world: &World, ecosystem: &str, package: &str, releases: &[(&str, i64)]) {
    let releases = json!(
        releases
            .iter()
            .map(|(version, released_at)| json!([version, released_at, "", null]))
            .collect::<Vec<_>>()
    )
    .to_string();
    let (ecosystem, package) = (ecosystem.to_owned(), package.to_owned());
    world
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO upstream (package_id, status, releases, ok_at, checked_at, next_check_at)
                 SELECT id, 'ok', :releases, 1000, 2000, 3000
                 FROM packages WHERE ecosystem = :ecosystem AND name = :package",
                named_params! { ":releases": releases, ":ecosystem": ecosystem, ":package": package },
            )?;
            drift::recompute(conn, Scope::All, now())
        })
        .await
        .unwrap();
}

/// Ada owns web-01 (major, minor, patch drift) and web-02 (co-owned with Bob, patch drift, stale),
/// and `idle`, which never reported. Bob owns the public host `shared-ci`, which is up to date.
async fn seeded() -> Seeded {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let bob = world.user("bob").await;

    let web_01 = world.host("web-01", &[&ada], Access::Owned).await;
    let deb = deb_source(&[
        ("openssl", "3.0.1", "3.0.2"),
        ("libc6", "2.36", "3.0"),
        ("curl", "7.1", "7.2"),
    ]);
    let python = app_source("pypi", "/srv/blog/.venv", &[("Flask", "3.0.2")]);
    world.report(&web_01, vec![deb, python]).await;
    seed_upstream(
        &world,
        "pypi",
        "flask",
        &[("3.0.2", 1_700_000_000), ("4.1.0", 1_760_000_000)],
    )
    .await;

    let web_02 = world.host("web-02", &[&ada, &bob], Access::Owned).await;
    world
        .report(&web_02, vec![deb_source(&[("openssl", "3.0.2", "3.0.3")])])
        .await;
    world
        .db
        .write(|conn| {
            conn.execute(
                "UPDATE hosts SET last_report_at = 1 WHERE name = 'web-02'",
                [],
            )
        })
        .await
        .unwrap();

    world.host("idle", &[&ada], Access::Owned).await;
    let shared_ci = world.host("shared-ci", &[&bob], Access::Public).await;
    world
        .report(&shared_ci, vec![deb_source(&[("zlib1g", "1.3", "1.3")])])
        .await;
    Seeded {
        world,
        ada,
        bob,
        web_01,
    }
}

fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn ecosystems_come_from_the_registry() {
    let Seeded { world, ada, .. } = seeded().await;
    let ecosystems = world.get(&ada, "/api/v1/ecosystems").await.ok();
    assert_eq!(
        ecosystems[0],
        json!({ "id": "deb", "label": "Debian and Ubuntu" })
    );
    assert_eq!(ecosystems.as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn environments_list_only_those_with_a_visible_host() {
    let Seeded { world, ada, .. } = seeded().await;
    assert_eq!(
        world.get(&ada, "/api/v1/environments").await.ok(),
        json!(["cloud"])
    );

    let lonely = world.user("lonely").await;
    let hidden = world.host("hidden", &[&lonely], Access::Owned).await;
    world.report(&hidden, vec![]).await;
    world
        .db
        .write(|conn| conn.execute("UPDATE environments SET name = 'secret'", []))
        .await
        .unwrap();
    let hidden_from_ada = world.get(&ada, "/api/v1/environments").await.ok();
    assert_eq!(
        hidden_from_ada,
        json!(["secret"]),
        "public and own hosts share the one renamed environment"
    );
    let outsider = world.user("outsider").await;
    let only_public = world.get(&outsider, "/api/v1/environments").await.ok();
    assert_eq!(
        only_public,
        json!(["secret"]),
        "the public host keeps it listed"
    );
}

#[tokio::test]
async fn hosts_are_listed_worst_first_with_rollups() {
    let Seeded { world, ada, .. } = seeded().await;
    let hosts = world.get(&ada, "/api/v1/hosts").await.ok();
    assert_eq!(names(&hosts), ["web-01", "web-02", "idle", "shared-ci"]);

    let web_01 = &hosts[0];
    assert_eq!(
        web_01["counts"],
        json!({ "current": 0, "patch": 1, "minor": 1, "major": 2, "unknown": 0 })
    );
    assert_eq!(web_01["relation"], "mine");
    assert_eq!(web_01["access"], "owned");
    assert_eq!(web_01["environment"], "cloud");
    assert_eq!(web_01["hostname"], "web-01.example.com");
    assert_eq!(web_01["owners"], json!([{ "id": 1, "name": "ada" }]));
    assert_eq!(web_01["stale"], false);
    assert_eq!(web_01["reboot_required"], false);
    assert_eq!(web_01["agent_version"], "0.1.0");

    assert_eq!(hosts[1]["relation"], "co-owned");
    assert_eq!(hosts[1]["stale"], true, "last report in 1970");
    assert_eq!(hosts[1]["last_report_at"], "1970-01-01T00:00:01Z");
    assert_eq!(hosts[2]["last_report_at"], Value::Null);
    assert_eq!(hosts[2]["stale"], true, "never reported");
    assert_eq!(hosts[3]["relation"], "public");
    assert_eq!(hosts[3]["counts"]["current"], 1);
}

#[tokio::test]
async fn host_filters_apply_in_the_query() {
    let Seeded { world, ada, .. } = seeded().await;
    let filtered = |query: &'static str| {
        let (world, ada) = (&world, &ada);
        async move {
            let hosts = world.get(ada, &format!("/api/v1/hosts?{query}")).await.ok();
            names(&hosts)
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(filtered("access=mine").await, ["web-01", "idle"]);
    assert_eq!(filtered("access=co-owned").await, ["web-02"]);
    assert_eq!(filtered("access=public").await, ["shared-ci"]);
    assert_eq!(filtered("ecosystem=pypi").await, ["web-01"]);
    assert_eq!(filtered("drift=major").await, ["web-01"]);
    assert_eq!(filtered("drift=patch").await, ["web-01", "web-02"]);
    assert_eq!(filtered("drift=current").await, ["shared-ci"]);
    assert_eq!(
        filtered("environment=cloud").await,
        ["web-01", "web-02", "shared-ci"]
    );
    assert_eq!(filtered("environment=nowhere").await, Vec::<String>::new());

    let pypi_only = world.get(&ada, "/api/v1/hosts?ecosystem=pypi").await.ok();
    assert_eq!(
        pypi_only[0]["counts"],
        json!({ "current": 0, "patch": 0, "minor": 0, "major": 1, "unknown": 0 })
    );
}

#[tokio::test]
async fn overview_totals_worst_stale_and_recent_changes() {
    let Seeded { world, ada, .. } = seeded().await;
    let overview = world.get(&ada, "/api/v1/overview").await.ok();
    assert_eq!(overview["host_count"], 4);
    assert_eq!(
        overview["totals"],
        json!({ "current": 1, "patch": 2, "minor": 1, "major": 2, "unknown": 0 })
    );
    assert_eq!(names(&overview["worst_hosts"]), ["web-01", "web-02"]);
    assert_eq!(names(&overview["stale_hosts"]), ["web-02", "idle"]);

    let changes = overview["recent_changes"].as_array().unwrap();
    assert_eq!(changes.len(), 4, "one source_added per reporting host");
    assert_eq!(changes[0]["kind"], "source_added");
    assert!(changes[0]["host_name"].is_string() && changes[0]["at"].is_string());

    let majors = world.get(&ada, "/api/v1/overview?drift=major").await.ok();
    assert_eq!(majors["host_count"], 1);
}

#[tokio::test]
async fn host_detail_and_packages_follow_the_documented_shape() {
    let Seeded {
        world, ada, web_01, ..
    } = seeded().await;
    let detail = world
        .get(&ada, &format!("/api/v1/hosts/{}", web_01.id))
        .await
        .ok();
    assert_eq!(detail["name"], "web-01");
    assert_eq!(detail["os_name"], "Debian GNU/Linux 13 (trixie)");

    let packages = world
        .get(&ada, &format!("/api/v1/hosts/{}/packages", web_01.id))
        .await
        .ok();
    assert_eq!(packages["host"]["name"], "web-01");
    let sources = packages["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);

    let python = sources
        .iter()
        .find(|source| source["ecosystem"] == "pypi")
        .unwrap();
    assert_eq!(python["kind"], "app");
    assert_eq!(python["container"], Value::Null);
    assert_eq!(python["app"], "/srv/blog");
    assert_eq!(python["location"], "/srv/blog/.venv");
    assert_eq!(python["error"], Value::Null);
    assert_eq!(
        python["counts"],
        json!({ "current": 0, "patch": 0, "minor": 0, "major": 1, "unknown": 0 })
    );
    let flask = &python["packages"][0];
    assert_eq!(flask["name"], "flask");
    assert_eq!(flask["version"], "3.0.2");
    assert_eq!(flask["latest"], "4.1.0");
    assert_eq!(flask["latest_in_major"], Value::Null);
    assert_eq!(flask["drift"], "major");
    assert_eq!(flask["releases_behind"], 1);
    assert_eq!(flask["behind_since"], "2025-10-09T08:53:20Z");
    assert_eq!(flask["counted"], true);
    assert_eq!(flask["rule"], Value::Null);
    assert_eq!(
        flask["upstream"],
        json!({ "status": "ok", "checked_at": "1970-01-01T00:33:20Z" })
    );

    let system = sources
        .iter()
        .find(|source| source["ecosystem"] == "deb")
        .unwrap();
    let curl = system["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "curl")
        .unwrap();
    assert_eq!(curl["latest"], "7.2");
    assert_eq!(curl["drift"], "minor");
    assert_eq!(curl["upstream"], Value::Null);
}

#[tokio::test]
async fn host_header_carries_the_age_of_the_apt_lists() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let host = world.host("web-03", &[&ada], Access::Owned).await;
    let mut deb = deb_source(&[("curl", "7.1", "7.1")]);
    deb["channel"] = json!({ "lists_updated_at": "2026-11-20T06:02:11Z" });
    world.report(&host, vec![deb]).await;
    let idle = world.host("idle", &[&ada], Access::Owned).await;

    for path in [
        format!("/api/v1/hosts/{}", host.id),
        format!("/api/v1/hosts/{}/packages", host.id),
    ] {
        let reply = world.get(&ada, &path).await.ok();
        let header = reply.get("host").unwrap_or(&reply);
        assert_eq!(
            header["apt_lists_updated_at"], "2026-11-20T06:02:11Z",
            "{path}"
        );
    }
    let idle = world
        .get(&ada, &format!("/api/v1/hosts/{}", idle.id))
        .await
        .ok();
    assert_eq!(idle["apt_lists_updated_at"], Value::Null);
}

#[tokio::test]
async fn enrolling_returns_a_token_that_reports_and_an_install_command() {
    let Seeded {
        world, ada, bob, ..
    } = seeded().await;
    let body = json!({ "name": "db-01", "access": "owned", "owners": [ada.id, bob.id], "environment": "prod" });
    let enrolled = world
        .send(
            Some(Auth::Session(&ada)),
            Method::POST,
            "/api/v1/hosts",
            Some(body),
        )
        .await
        .ok();
    let token = enrolled["token"].as_str().unwrap();
    assert!(token.starts_with("prs_h_"));
    assert_eq!(
        enrolled["install_command"],
        format!(
            "curl -fsSL http://localhost:8443/install-agent.sh | sudo sh -s -- --token {token} --environment prod"
        )
    );
    assert_eq!(enrolled["host"]["name"], "db-01");
    assert_eq!(enrolled["host"]["relation"], "co-owned");
    assert_eq!(enrolled["host"]["stale"], true);

    let report = common::report_body("db-01", "2026-12-06T10:00:00Z", vec![]);
    let accepted = world
        .send(
            Some(Auth::Bearer(token)),
            Method::POST,
            "/api/v1/reports",
            Some(report),
        )
        .await;
    assert_eq!(accepted.status, StatusCode::OK);
    assert_eq!(
        world.get(&bob, "/api/v1/hosts/5").await.ok()["name"],
        "db-01"
    );
}

#[tokio::test]
async fn enrolling_rejects_bad_requests() {
    let Seeded {
        world, ada, bob, ..
    } = seeded().await;
    let enroll = |body: Value| {
        world.send(
            Some(Auth::Session(&ada)),
            Method::POST,
            "/api/v1/hosts",
            Some(body),
        )
    };
    let cases = [
        (
            json!({ "name": "x", "access": "owned", "owners": [bob.id] }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "x", "access": "owned", "owners": [ada.id, 999] }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "  ", "access": "owned" }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "x", "access": "owned", "environment": "a b; rm -rf /" }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "web-01", "access": "owned" }),
            StatusCode::CONFLICT,
        ),
    ];
    for (body, expected) in cases {
        let reply = enroll(body.clone()).await;
        assert_eq!(reply.status, expected, "{body}: {}", reply.text);
    }
    let defaulted = enroll(json!({ "name": "solo", "access": "public" }))
        .await
        .ok();
    assert_eq!(
        defaulted["host"]["owners"],
        json!([{ "id": ada.id, "name": "ada" }])
    );
    assert!(
        defaulted["install_command"]
            .as_str()
            .unwrap()
            .ends_with("--environment default")
    );
}

#[tokio::test]
async fn owners_rename_change_access_and_delete() {
    let Seeded {
        world,
        ada,
        bob,
        web_01,
        ..
    } = seeded().await;
    let path = format!("/api/v1/hosts/{}", web_01.id);
    let patched = world
        .as_user(
            &ada,
            Method::PATCH,
            &path,
            Some(json!({ "name": "web-main", "access": "public" })),
        )
        .await
        .ok();
    assert_eq!(
        (patched["name"].as_str(), patched["access"].as_str()),
        (Some("web-main"), Some("public"))
    );
    let conflict = world
        .as_user(
            &ada,
            Method::PATCH,
            &path,
            Some(json!({ "name": "web-02" })),
        )
        .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);

    // Bob sees the now public host but does not own it.
    let forbidden = world
        .as_user(
            &bob,
            Method::PATCH,
            &path,
            Some(json!({ "name": "mine-now" })),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    assert_eq!(
        world
            .as_user(&bob, Method::DELETE, &path, None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    assert_eq!(
        world
            .as_user(&ada, Method::DELETE, &path, None)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        world.as_user(&ada, Method::GET, &path, None).await.status,
        StatusCode::NOT_FOUND
    );
    let remaining = world.get(&ada, "/api/v1/hosts").await.ok();
    assert!(!names(&remaining).contains(&"web-main"));
}

#[tokio::test]
async fn owner_lists_are_replaced_whole_and_never_emptied() {
    let Seeded {
        world,
        ada,
        bob,
        web_01,
        ..
    } = seeded().await;
    let path = format!("/api/v1/hosts/{}/owners", web_01.id);
    let put = |owners: Value| {
        world.send(
            Some(Auth::Session(&ada)),
            Method::PUT,
            &path,
            Some(json!({ "owners": owners })),
        )
    };

    assert_eq!(put(json!([])).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        put(json!([ada.id, 999])).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put(json!([ada.id, bob.id, bob.id])).await.status,
        StatusCode::NO_CONTENT
    );
    let detail = world
        .get(&bob, &format!("/api/v1/hosts/{}", web_01.id))
        .await
        .ok();
    assert_eq!(
        detail["owners"],
        json!([{ "id": ada.id, "name": ada.name }, { "id": bob.id, "name": "bob" }])
    );
    assert_eq!(detail["relation"], "co-owned");
}

#[tokio::test]
async fn package_search_filters_and_pages_by_ecosystem_and_name() {
    let Seeded { world, ada, .. } = seeded().await;
    let all = world.get(&ada, "/api/v1/packages").await.ok();
    let listed: Vec<_> = all["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            format!(
                "{}/{}",
                p["ecosystem"].as_str().unwrap(),
                p["name"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            "deb/curl",
            "deb/libc6",
            "deb/openssl",
            "deb/zlib1g",
            "pypi/flask"
        ]
    );
    assert_eq!(all["next_cursor"], Value::Null);

    let openssl = world.get(&ada, "/api/v1/packages?q=SSL").await.ok();
    let package = &openssl["packages"][0];
    assert_eq!(package["name"], "openssl");
    assert_eq!(
        (package["hosts"].as_i64(), package["sources"].as_i64()),
        (Some(2), Some(2))
    );
    assert_eq!(package["counts"]["patch"], 2);
    assert_eq!(package["worst_drift"], "patch");

    let majors = world.get(&ada, "/api/v1/packages?drift=major").await.ok();
    assert_eq!(names(&majors["packages"]), ["libc6", "flask"]);
    let pypi = world
        .get(&ada, "/api/v1/packages?ecosystem=pypi")
        .await
        .ok();
    assert_eq!(names(&pypi["packages"]), ["flask"]);

    let first = world.get(&ada, "/api/v1/packages?limit=2").await.ok();
    assert_eq!(names(&first["packages"]), ["curl", "libc6"]);
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = world
        .get(&ada, &format!("/api/v1/packages?limit=2&cursor={cursor}"))
        .await
        .ok();
    assert_eq!(names(&second["packages"]), ["openssl", "zlib1g"]);
    let last_cursor = second["next_cursor"].as_str().unwrap();
    let third = world
        .get(
            &ada,
            &format!("/api/v1/packages?limit=2&cursor={last_cursor}"),
        )
        .await
        .ok();
    assert_eq!(names(&third["packages"]), ["flask"]);
    assert_eq!(third["next_cursor"], Value::Null);

    let bad = world.get(&ada, "/api/v1/packages?cursor=%25%25").await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn package_detail_lists_visible_rows_and_upstream() {
    let Seeded { world, ada, .. } = seeded().await;
    // The URL spelling is normalized like the stored name.
    let flask = world.get(&ada, "/api/v1/packages/pypi/Flask").await.ok();
    assert_eq!(
        (flask["ecosystem"].as_str(), flask["name"].as_str()),
        (Some("pypi"), Some("flask"))
    );
    assert_eq!(
        flask["upstream"],
        json!({
            "status": "ok",
            "error": null,
            "latest": "4.1.0",
            "latest_tag": null,
            "latest_released_at": "2025-10-09T08:53:20Z",
            "checked_at": "1970-01-01T00:33:20Z",
            "ok_at": "1970-01-01T00:16:40Z"
        })
    );
    let row = &flask["rows"][0];
    assert_eq!(
        (row["host_name"].as_str(), row["source"].as_str()),
        (Some("web-01"), Some("/srv/blog/.venv (pypi)"))
    );
    assert_eq!(
        (
            row["version"].as_str(),
            row["latest"].as_str(),
            row["drift"].as_str()
        ),
        (Some("3.0.2"), Some("4.1.0"), Some("major"))
    );
    assert_eq!(row["releases_behind"], 1);
    assert_eq!(row["counted"], true);

    let openssl = world.get(&ada, "/api/v1/packages/deb/openssl").await.ok();
    assert_eq!(openssl["upstream"], Value::Null);
    assert_eq!(openssl["rows"].as_array().unwrap().len(), 2);

    let unknown = world.get(&ada, "/api/v1/packages/cobol/anything").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn scoped_npm_names_with_a_slash_resolve() {
    let Seeded { world, ada, .. } = seeded().await;
    let web_03 = world.host("web-03", &[&ada], Access::Owned).await;
    let npm = app_source("npm", "/srv/app", &[("@types/node", "20.1.0")]);
    world.report(&web_03, vec![npm]).await;
    let detail = world
        .get(&ada, "/api/v1/packages/npm/@types/node")
        .await
        .ok();
    assert_eq!(detail["name"], "@types/node");
    assert_eq!(detail["rows"][0]["host_name"], "web-03");
}

#[tokio::test]
async fn api_tokens_read_but_cannot_enroll_or_change_owners() {
    let Seeded {
        world, ada, web_01, ..
    } = seeded().await;
    let token = Some(Auth::ApiToken(&ada));
    let hosts = world.send(token, Method::GET, "/api/v1/hosts", None).await;
    assert_eq!(hosts.status, StatusCode::OK);

    let enroll = json!({ "name": "by-token", "access": "owned" });
    let enrolled = world
        .send(token, Method::POST, "/api/v1/hosts", Some(enroll))
        .await;
    assert_eq!(enrolled.status, StatusCode::FORBIDDEN);

    let path = format!("/api/v1/hosts/{}/owners", web_01.id);
    let owners = json!({ "owners": [ada.id] });
    let replaced = world.send(token, Method::PUT, &path, Some(owners)).await;
    assert_eq!(replaced.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn status_reports_the_resolver_and_failed_lookups() {
    let Seeded { world, ada, .. } = seeded().await;
    assert_eq!(
        world.get(&ada, "/api/v1/status").await.ok(),
        json!({ "resolver": null, "upstream_errors": 0, "outbox_queued": 0, "outbox_given_up": 0 })
    );
    world
        .db
        .write(|conn| {
            conn.execute(
                "INSERT INTO server_state (key, value) VALUES ('resolver',
                 '{\"started_at\":100,\"finished_at\":160,\"checked\":5,\"errors\":1}')",
                [],
            )?;
            conn.execute(
                "INSERT INTO upstream (package_id, status, error, checked_at, next_check_at)
                 SELECT id, 'error', 'registry timeout', 1, 2 FROM packages WHERE name = 'curl'",
                [],
            )
        })
        .await
        .unwrap();
    assert_eq!(
        world.get(&ada, "/api/v1/status").await.ok(),
        json!({
            "resolver": {
                "started_at": "1970-01-01T00:01:40Z",
                "finished_at": "1970-01-01T00:02:40Z",
                "checked": 5,
                "errors": 1
            },
            "upstream_errors": 1,
            "outbox_queued": 0,
            "outbox_given_up": 0
        })
    );
}

#[tokio::test]
async fn users_can_be_searched_by_name_or_email() {
    let Seeded { world, ada, .. } = seeded().await;
    let found = world.get(&ada, "/api/v1/users?q=BO").await.ok();
    assert_eq!(
        found,
        json!([{ "id": 2, "name": "bob", "email": "bob@example.com" }])
    );
    assert_eq!(
        world
            .get(&ada, "/api/v1/users")
            .await
            .ok()
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn requests_without_credentials_are_unauthorized() {
    let Seeded { world, .. } = seeded().await;
    for path in [
        "/api/v1/hosts",
        "/api/v1/overview",
        "/api/v1/packages",
        "/api/v1/status",
    ] {
        let reply = world.send(None, Method::GET, path, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
#[ignore = "benchmark; run with --release -- --ignored --nocapture"]
async fn dashboard_queries_over_fifty_hosts_with_four_hundred_packages() {
    let world = World::new().await;
    let ada = world.user("ada").await;
    for number in 0..50 {
        let host = world
            .host(&format!("bench-{number:02}"), &[&ada], Access::Owned)
            .await;
        let versions = ["1.0", "1.1", "2.0"];
        let packages: Vec<(String, &str, &str)> = (0..400)
            .map(|i| (format!("pkg-{i:03}"), versions[(i + number) % 3], "2.0"))
            .collect();
        let packages: Vec<(&str, &str, &str)> = packages
            .iter()
            .map(|(n, v, c)| (n.as_str(), *v, *c))
            .collect();
        world.report(&host, vec![deb_source(&packages)]).await;
    }
    for path in [
        "/api/v1/hosts",
        "/api/v1/overview",
        "/api/v1/packages?limit=200",
    ] {
        let started = Instant::now();
        let reply = world.get(&ada, path).await;
        let elapsed = started.elapsed();
        assert_eq!(reply.status, StatusCode::OK);
        println!(
            "GET {path}: {} ms, {} bytes",
            elapsed.as_millis(),
            reply.text.len()
        );
    }
}
