//! U4: environment, access relation, ecosystem, drift class and name filters on overview, hosts and packages.

mod common;

use axum::http::{Method, StatusCode};
use common::{Account, Auth, Host, World, deb_source, report_body};
use priscus_server::auth::Access;
use serde_json::{Value, json};

struct Fleet {
    world: World,
    alice: Account,
    vault: Host,
}

async fn report_in(world: &World, host: &Host, environment: &str, sources: Vec<Value>) {
    let mut body = report_body(&host.name, "2026-12-06T10:00:00Z", sources);
    body["host"]["environment"] = json!(environment);
    let reply = world
        .send(
            Some(Auth::Bearer(&host.token)),
            Method::POST,
            "/api/v1/reports",
            Some(body),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text);
}

fn pypi_source(packages: &[(&str, &str)]) -> Value {
    json!({
        "kind": "app",
        "ecosystem": "pypi",
        "location": "/srv/blog/.venv",
        "app": "/srv/blog",
        "read_from": "/srv/blog/.venv",
        "packages": packages
            .iter()
            .map(|(name, version)| json!({ "name": name, "version": version }))
            .collect::<Vec<_>>(),
    })
}

/// Alice sees `web-mine` (hers), `web-shared` (co-owned with Bob) and `pub-ci` (Carol's, public).
/// Carol's private `vault` is hidden from her, and holds the only `zz-vault` package.
async fn fleet() -> Fleet {
    let world = World::new().await;
    let alice = world.user("alice").await;
    let bob = world.user("bob").await;
    let carol = world.user("carol").await;

    let web_mine = world.host("web-mine", &[&alice], Access::Owned).await;
    let deb = deb_source(&[("openssl", "1.0", "2.0")]);
    report_in(
        &world,
        &web_mine,
        "prod",
        vec![deb, pypi_source(&[("Flask", "1.0")])],
    )
    .await;

    let web_shared = world
        .host("web-shared", &[&alice, &bob], Access::Owned)
        .await;
    let deb = deb_source(&[("openssl", "1.0", "1.1"), ("curl", "1.0.0", "1.0.1")]);
    report_in(&world, &web_shared, "staging", vec![deb]).await;

    let pub_ci = world.host("pub-ci", &[&carol], Access::Public).await;
    let deb = deb_source(&[("openssl", "1.0.0", "1.0.1")]);
    world.report(&pub_ci, vec![deb]).await;

    let vault = world.host("vault", &[&carol], Access::Owned).await;
    let deb = deb_source(&[("openssl", "1.0", "2.0"), ("zz-vault", "1.0", "2.0")]);
    report_in(&world, &vault, "secret", vec![deb]).await;

    Fleet {
        world,
        alice,
        vault,
    }
}

fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

impl Fleet {
    async fn hosts(&self, query: &str) -> Vec<String> {
        let hosts = self
            .world
            .get(&self.alice, &format!("/api/v1/hosts?{query}"))
            .await
            .ok();
        let mut hosts: Vec<String> = names(&hosts).into_iter().map(str::to_owned).collect();
        hosts.sort();
        hosts
    }

    async fn packages(&self, query: &str) -> Vec<String> {
        let page = self
            .world
            .get(&self.alice, &format!("/api/v1/packages?{query}"))
            .await
            .ok();
        names(&page["packages"])
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    async fn overview_hosts(&self, query: &str) -> i64 {
        let overview = self
            .world
            .get(&self.alice, &format!("/api/v1/overview?{query}"))
            .await
            .ok();
        overview["host_count"].as_i64().unwrap()
    }

    /// How many hosts report `package`, as the package list counts them.
    async fn package_hosts(&self, query: &str, package: &str) -> i64 {
        let page = self
            .world
            .get(&self.alice, &format!("/api/v1/packages?{query}"))
            .await
            .ok();
        page["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == package)
            .map_or(0, |row| row["hosts"].as_i64().unwrap())
    }
}

#[tokio::test]
async fn u4_environment_filter() {
    let fleet = fleet().await;
    assert_eq!(fleet.hosts("environment=prod").await, ["web-mine"]);
    assert_eq!(fleet.hosts("environment=cloud").await, ["pub-ci"]);
    assert_eq!(fleet.hosts("environment=staging").await, ["web-shared"]);
    assert_eq!(fleet.overview_hosts("environment=staging").await, 1);
    assert_eq!(fleet.package_hosts("environment=prod", "openssl").await, 1);
    assert_eq!(
        fleet.packages("environment=staging").await,
        ["curl", "openssl"]
    );
}

#[tokio::test]
async fn u4_access_filter() {
    let fleet = fleet().await;
    assert_eq!(fleet.hosts("access=mine").await, ["web-mine"]);
    assert_eq!(fleet.hosts("access=co-owned").await, ["web-shared"]);
    assert_eq!(fleet.hosts("access=public").await, ["pub-ci"]);
    assert_eq!(fleet.overview_hosts("access=public").await, 1);
    assert_eq!(fleet.package_hosts("access=co-owned", "openssl").await, 1);
    assert_eq!(fleet.packages("access=public").await, ["openssl"]);
}

#[tokio::test]
async fn u4_ecosystem_filter() {
    let fleet = fleet().await;
    assert_eq!(fleet.hosts("ecosystem=pypi").await, ["web-mine"]);
    assert_eq!(fleet.overview_hosts("ecosystem=pypi").await, 1);
    assert_eq!(fleet.packages("ecosystem=pypi").await, ["flask"]);
    assert_eq!(fleet.packages("ecosystem=deb").await, ["curl", "openssl"]);
}

#[tokio::test]
async fn u4_drift_filter() {
    let fleet = fleet().await;
    assert_eq!(fleet.hosts("drift=major").await, ["web-mine"]);
    assert_eq!(fleet.hosts("drift=minor").await, ["web-shared"]);
    assert_eq!(fleet.hosts("drift=patch").await, ["pub-ci", "web-shared"]);
    assert_eq!(fleet.overview_hosts("drift=patch").await, 2);
    assert_eq!(fleet.packages("drift=patch").await, ["curl", "openssl"]);
    assert_eq!(fleet.packages("drift=major").await, ["openssl"]);
    assert_eq!(fleet.packages("drift=unknown").await, ["flask"]);
}

#[tokio::test]
async fn u4_name_search_is_case_insensitive_and_literal() {
    let fleet = fleet().await;
    assert_eq!(fleet.hosts("q=WEB").await, ["web-mine", "web-shared"]);
    assert_eq!(fleet.hosts("q=ci").await, ["pub-ci"]);
    assert_eq!(fleet.overview_hosts("q=web-s").await, 1);
    assert_eq!(fleet.packages("q=SSL").await, ["openssl"]);
    for wildcard in ["%25", "_", "'%20OR%201=1"] {
        assert!(fleet.hosts(&format!("q={wildcard}")).await.is_empty());
        assert!(fleet.packages(&format!("q={wildcard}")).await.is_empty());
    }
}

#[tokio::test]
async fn u4_filters_combine() {
    let fleet = fleet().await;
    assert_eq!(
        fleet.hosts("environment=cloud&drift=patch").await,
        ["pub-ci"]
    );
    assert_eq!(
        fleet.hosts("environment=prod&access=mine&q=web").await,
        ["web-mine"]
    );
    assert!(
        fleet
            .hosts("environment=staging&access=mine")
            .await
            .is_empty()
    );
    assert_eq!(
        fleet
            .overview_hosts("environment=prod&ecosystem=deb&drift=major")
            .await,
        1
    );
    assert_eq!(
        fleet
            .package_hosts("environment=cloud&access=public&drift=patch", "openssl")
            .await,
        1
    );
    assert!(
        fleet
            .packages("environment=prod&access=co-owned")
            .await
            .is_empty()
    );
    assert_eq!(
        fleet
            .packages("ecosystem=deb&q=url&environment=staging")
            .await,
        ["curl"]
    );
}

#[tokio::test]
async fn u4_filters_never_reveal_hidden_hosts() {
    let fleet = fleet().await;
    for query in [
        "environment=secret",
        "q=vault",
        "q=zz-vault",
        "access=mine&environment=secret",
        "access=public&q=vault",
        "drift=major&q=vault",
    ] {
        assert!(fleet.hosts(query).await.is_empty(), "hosts?{query}");
        assert_eq!(fleet.overview_hosts(query).await, 0, "overview?{query}");
        assert!(fleet.packages(query).await.is_empty(), "packages?{query}");
    }
    // The hidden host also holds a major openssl and the only zz-vault package.
    assert_eq!(fleet.package_hosts("drift=major", "openssl").await, 3);
    assert_eq!(fleet.package_hosts("", "openssl").await, 3);
    assert!(!fleet.packages("").await.contains(&"zz-vault".to_owned()));

    let hosts = fleet.world.get(&fleet.alice, "/api/v1/hosts").await.ok();
    let host_ids: Vec<i64> = hosts
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["id"].as_i64().unwrap())
        .collect();
    assert!(
        !host_ids.contains(&fleet.vault.id),
        "{} sees vault",
        fleet.alice.name
    );

    let environments = fleet
        .world
        .get(&fleet.alice, "/api/v1/environments")
        .await
        .ok();
    assert_eq!(environments, json!(["cloud", "prod", "staging"]));
    for path in [
        "/api/v1/overview?drift=major",
        "/api/v1/hosts?q=v",
        "/api/v1/packages?q=vault",
    ] {
        let reply = fleet.world.get(&fleet.alice, path).await;
        assert!(
            !reply.text.contains("vault") && !reply.text.contains("secret"),
            "{path}: {}",
            reply.text
        );
    }
}

#[tokio::test]
async fn u4_invalid_filter_values_are_bad_requests() {
    let fleet = fleet().await;
    for path in [
        "/api/v1/hosts?access=everyone",
        "/api/v1/packages?drift=huge",
        "/api/v1/overview?access=x",
    ] {
        let reply = fleet.world.get(&fleet.alice, path).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn u4_filters_apply_to_personal_api_tokens_too() {
    let fleet = fleet().await;
    let reply = fleet
        .world
        .send(
            Some(Auth::ApiToken(&fleet.alice)),
            Method::GET,
            "/api/v1/hosts?access=public",
            None,
        )
        .await;
    assert_eq!(names(&reply.ok()), ["pub-ci"]);
}
