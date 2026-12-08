//! Acceptance check 5: rules hide exactly the packages they target, at every level, and a snoozed
//! drift returns when its date passes or a newer version appears.

mod common;

use axum::http::{Method, StatusCode};
use common::{Account, Auth, Host, Reply, World, deb_source, report_body};
use priscus_server::auth::Access;
use priscus_server::drift::{self, Scope};
use priscus_server::now;
use serde_json::{Value, json};

struct Fixture {
    world: World,
    ada: Account,
    bob: Account,
    /// Ada's, in `cloud`, with a system source and a container source.
    web_01: Host,
    /// Ada's and Bob's, in `cloud`.
    web_02: Host,
    /// Ada's, in `lab`.
    lab_01: Host,
    /// Bob's public host, in `lab`.
    lab_02: Host,
}

const FIRST_REPORT: &str = "2026-12-06T10:00:00Z";

/// `curl` is a major behind and `openssl` a minor behind on every source.
fn sources(candidate: &str) -> Vec<Value> {
    vec![deb_source(&[
        ("curl", "1.0", candidate),
        ("openssl", "1.0", "1.1"),
    ])]
}

fn container_source() -> Value {
    let mut source = deb_source(&[("curl", "1.0", "2.0")]);
    source["kind"] = json!("container");
    source["container"] =
        json!({ "name": "wiki", "id": "4f1c", "image": "wiki:2", "runtime": "podman" });
    source
}

async fn report(
    world: &World,
    host: &Host,
    environment: &str,
    generated_at: &str,
    sources: Vec<Value>,
) {
    let mut body = report_body(&host.name, generated_at, sources);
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

async fn fixture() -> Fixture {
    let world = World::new().await;
    let ada = world.user("ada").await;
    let bob = world.user("bob").await;
    let web_01 = world.host("web-01", &[&ada], Access::Owned).await;
    let web_02 = world.host("web-02", &[&ada, &bob], Access::Owned).await;
    let lab_01 = world.host("lab-01", &[&ada], Access::Owned).await;
    let lab_02 = world.host("lab-02", &[&bob], Access::Public).await;
    let mut with_container = sources("2.0");
    with_container.push(container_source());
    world.report(&web_01, with_container).await;
    world.report(&web_02, sources("2.0")).await;
    report(&world, &lab_01, "lab", FIRST_REPORT, sources("2.0")).await;
    report(&world, &lab_02, "lab", FIRST_REPORT, sources("2.0")).await;
    Fixture {
        world,
        ada,
        bob,
        web_01,
        web_02,
        lab_01,
        lab_02,
    }
}

impl Fixture {
    async fn packages(&self, host: &Host) -> Value {
        let path = format!("/api/v1/hosts/{}/packages", host.id);
        self.world.get(&self.ada, &path).await.ok()
    }

    /// The `(container or "system", package)` pairs on `host` that are behind but not counted.
    async fn hidden(&self, host: &Host) -> Vec<(String, String)> {
        let mut hidden = Vec::new();
        for source in self.packages(host).await["sources"].as_array().unwrap() {
            let origin = source["container"].as_str().unwrap_or("system");
            for package in source["packages"].as_array().unwrap() {
                let behind = !matches!(package["drift"].as_str(), Some("current" | "unknown"));
                if behind && package["counted"] == false {
                    hidden.push((
                        origin.to_owned(),
                        package["name"].as_str().unwrap().to_owned(),
                    ));
                }
            }
        }
        hidden
    }

    /// Every hidden `(host, origin, package)` over all hosts.
    async fn hidden_everywhere(&self) -> Vec<(String, String, String)> {
        let mut all = Vec::new();
        for host in [&self.web_01, &self.web_02, &self.lab_01, &self.lab_02] {
            for (origin, package) in self.hidden(host).await {
                all.push((host.name.clone(), origin, package));
            }
        }
        all
    }

    async fn source_id(&self, host: &Host, container: Option<&str>) -> i64 {
        let packages = self.packages(host).await;
        let source = packages["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|source| source["container"].as_str() == container)
            .unwrap();
        source["id"].as_i64().unwrap()
    }

    /// The ids of the rules `who` is shown, in the order given.
    async fn listed(&self, who: &Account) -> Vec<i64> {
        let reply = self.world.get(who, "/api/v1/rules").await;
        assert_eq!(reply.status, StatusCode::OK, "{}: {}", who.name, reply.text);
        let rules = reply.json();
        let ids = rules.as_array().unwrap().iter();
        ids.map(|rule| rule["id"].as_i64().unwrap()).collect()
    }

    async fn change(
        &self,
        who: &Account,
        method: Method,
        rule: &Value,
        body: Option<Value>,
    ) -> Reply {
        let path = format!("/api/v1/rules/{}", rule["id"]);
        self.world.as_user(who, method, &path, body).await
    }

    async fn create(&self, who: &Account, scope: Value, effect: Value) -> Value {
        let body =
            json!({ "ecosystem": "deb", "package": "curl", "scope": scope, "effect": effect });
        self.world
            .as_user(who, Method::POST, "/api/v1/rules", Some(body))
            .await
            .ok()
    }
}

fn triples(hidden: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
    hidden
        .iter()
        .map(|(host, origin, package)| (host.to_string(), origin.to_string(), package.to_string()))
        .collect()
}

#[tokio::test]
async fn r1_ignore_hides_exactly_the_packages_in_scope() {
    let ignore = json!({ "kind": "ignore" });
    // The scope is built from the fixture, which differs per case: so each case builds its own.
    for case in ["source", "host", "environment", "owned"] {
        let fixture = fixture().await;
        let (scope, hidden) = match case {
            "source" => (
                json!({ "kind": "source", "source_id": fixture.source_id(&fixture.web_01, None).await }),
                triples(&[("web-01", "system", "curl")]),
            ),
            "host" => (
                json!({ "kind": "host", "host_id": fixture.web_02.id }),
                triples(&[("web-02", "system", "curl")]),
            ),
            "environment" => (
                json!({ "kind": "environment", "name": "lab" }),
                triples(&[("lab-01", "system", "curl")]),
            ),
            _ => (
                json!({ "kind": "owned" }),
                triples(&[
                    ("web-01", "system", "curl"),
                    ("web-01", "wiki", "curl"),
                    ("web-02", "system", "curl"),
                    ("lab-01", "system", "curl"),
                ]),
            ),
        };
        let rule = fixture.create(&fixture.ada, scope, ignore.clone()).await;
        assert_eq!(fixture.hidden_everywhere().await, hidden, "{case}: {rule}");
        assert_eq!(rule["affects"], hidden.len(), "{case}: affects");
    }
}

#[tokio::test]
async fn r1_ignore_classes_hide_only_those_classes() {
    let fixture = fixture().await;
    let scope = json!({ "kind": "host", "host_id": fixture.web_01.id });
    fixture
        .create(
            &fixture.ada,
            scope.clone(),
            json!({ "kind": "ignore", "classes": ["minor"] }),
        )
        .await;
    assert_eq!(fixture.hidden(&fixture.web_01).await, [], "curl is a major");

    fixture
        .create(
            &fixture.ada,
            scope,
            json!({ "kind": "ignore", "classes": ["major"] }),
        )
        .await;
    assert_eq!(
        fixture.hidden(&fixture.web_01).await,
        [
            ("system".into(), "curl".into()),
            ("wiki".into(), "curl".into())
        ],
    );
}

#[tokio::test]
async fn r2_a_pin_accepts_the_range_and_keeps_the_true_latest() {
    let fixture = fixture().await;
    let scope = json!({ "kind": "host", "host_id": fixture.web_02.id });
    fixture
        .create(
            &fixture.ada,
            scope,
            json!({ "kind": "pin", "range": "1.*" }),
        )
        .await;
    let packages = fixture.packages(&fixture.web_02).await;
    let curl = &packages["sources"][0]["packages"][0];
    assert_eq!(curl["name"], "curl");
    assert_eq!(curl["latest"], "2.0");
    assert_eq!(curl["drift"], "current");
    assert_eq!(curl["counted"], false);
    assert_eq!(
        curl["rule"]["effect"],
        json!({ "kind": "pin", "range": "1.*" })
    );
}

fn in_one_hour() -> String {
    jiff::Timestamp::from_second(now() + 3600)
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn r3_a_snooze_returns_when_its_date_passes() {
    let fixture = fixture().await;
    let scope = json!({ "kind": "host", "host_id": fixture.web_02.id });
    let snooze = json!({ "kind": "snooze", "until": in_one_hour() });
    fixture.create(&fixture.ada, scope, snooze).await;
    assert_eq!(
        fixture.hidden(&fixture.web_02).await,
        [("system".into(), "curl".into())]
    );

    fixture
        .world
        .db
        .write(|conn| drift::recompute(conn, Scope::All, now() + 7200))
        .await
        .unwrap();
    assert_eq!(
        fixture.hidden(&fixture.web_02).await,
        [],
        "the snooze ended"
    );
    let packages = fixture.packages(&fixture.web_02).await;
    assert_eq!(packages["sources"][0]["packages"][0]["rule"], Value::Null);
}

#[tokio::test]
async fn r3_a_snooze_returns_when_a_newer_version_appears() {
    let fixture = fixture().await;
    let scope = json!({ "kind": "host", "host_id": fixture.web_02.id });
    let snooze = json!({ "kind": "snooze", "until_latest": "2.0" });
    fixture.create(&fixture.ada, scope, snooze).await;
    assert_eq!(
        fixture.hidden(&fixture.web_02).await,
        [("system".into(), "curl".into())]
    );

    report(
        &fixture.world,
        &fixture.web_02,
        "cloud",
        "2026-12-06T11:00:00Z",
        sources("2.1"),
    )
    .await;
    assert_eq!(
        fixture.hidden(&fixture.web_02).await,
        [],
        "2.1 is a different latest"
    );
}

#[tokio::test]
async fn a_rule_stops_applying_when_its_author_stops_owning_the_host() {
    let fixture = fixture().await;
    let scope = json!({ "kind": "host", "host_id": fixture.web_02.id });
    fixture
        .create(&fixture.ada, scope, json!({ "kind": "ignore" }))
        .await;
    assert_eq!(fixture.hidden(&fixture.web_02).await.len(), 1);

    let body = json!({ "owners": [fixture.bob.id] });
    let path = format!("/api/v1/hosts/{}/owners", fixture.web_02.id);
    let reply = fixture
        .world
        .as_user(&fixture.bob, Method::PUT, &path, Some(body))
        .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.text);

    let packages = fixture
        .world
        .get(
            &fixture.bob,
            &format!("/api/v1/hosts/{}/packages", fixture.web_02.id),
        )
        .await
        .ok();
    assert_eq!(packages["sources"][0]["packages"][0]["counted"], true);
}

#[tokio::test]
async fn only_owners_may_create_rules_and_hidden_hosts_are_not_found() {
    let fixture = fixture().await;
    let private = fixture
        .world
        .host("private-01", &[&fixture.bob], Access::Owned)
        .await;
    let ignore = json!({ "kind": "ignore" });
    for (scope, want) in [
        (
            json!({ "kind": "host", "host_id": fixture.lab_02.id }),
            StatusCode::FORBIDDEN,
        ),
        (
            json!({ "kind": "host", "host_id": private.id }),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({ "kind": "host", "host_id": 9999 }),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({ "kind": "source", "source_id": fixture.source_id(&fixture.lab_02, None).await }),
            StatusCode::FORBIDDEN,
        ),
        (
            json!({ "kind": "environment", "name": "nowhere" }),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({ "kind": "host", "host_id": fixture.lab_01.id }),
            StatusCode::OK,
        ),
    ] {
        let body =
            json!({ "ecosystem": "deb", "package": "curl", "scope": scope, "effect": ignore });
        let reply = fixture
            .world
            .as_user(&fixture.ada, Method::POST, "/api/v1/rules", Some(body))
            .await;
        assert_eq!(reply.status, want, "{scope}: {}", reply.text);
    }

    let nobody = fixture.world.user("nobody").await;
    let owned = json!({ "ecosystem": "deb", "package": "curl", "scope": { "kind": "owned" }, "effect": ignore });
    let reply = fixture
        .world
        .as_user(&nobody, Method::POST, "/api/v1/rules", Some(owned))
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN, "owning no host");
}

#[tokio::test]
async fn invalid_rules_are_refused() {
    let fixture = fixture().await;
    let host = json!({ "kind": "host", "host_id": fixture.web_01.id });
    for (ecosystem, package, effect) in [
        ("deb", "curl", json!({ "kind": "snooze" })),
        ("deb", "curl", json!({ "kind": "ignore", "classes": [] })),
        (
            "deb",
            "curl",
            json!({ "kind": "ignore", "classes": ["current"] }),
        ),
        ("deb", "  ", json!({ "kind": "ignore" })),
        ("cobol", "curl", json!({ "kind": "ignore" })),
    ] {
        let body =
            json!({ "ecosystem": ecosystem, "package": package, "scope": host, "effect": effect });
        let reply = fixture
            .world
            .as_user(&fixture.ada, Method::POST, "/api/v1/rules", Some(body))
            .await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{effect}: {}",
            reply.text
        );
    }
    let bad_range = json!({ "ecosystem": "deb", "package": "curl", "scope": host, "effect": { "kind": "pin", "range": "3" } });
    let reply = fixture
        .world
        .as_user(&fixture.ada, Method::POST, "/api/v1/rules", Some(bad_range))
        .await;
    assert!(reply.status.is_client_error(), "{}", reply.text);
}

#[tokio::test]
async fn rules_are_listed_to_those_who_can_see_what_they_affect() {
    let fixture = fixture().await;
    let on_web_01 = fixture
        .create(
            &fixture.ada,
            json!({ "kind": "host", "host_id": fixture.web_01.id }),
            json!({ "kind": "ignore" }),
        )
        .await;
    let owned = fixture
        .create(
            &fixture.ada,
            json!({ "kind": "owned" }),
            json!({ "kind": "ignore" }),
        )
        .await;
    assert_eq!(on_web_01["author"]["name"], "ada");
    assert_eq!(on_web_01["scope"]["name"], "web-01");

    let (host_rule, owned_rule) = (
        on_web_01["id"].as_i64().unwrap(),
        owned["id"].as_i64().unwrap(),
    );
    assert_eq!(
        fixture.listed(&fixture.ada).await,
        [owned_rule, host_rule],
        "newest first"
    );
    // Bob co-owns web-02, which Ada's owned rule decides, but web-01 is hidden from him.
    assert_eq!(fixture.listed(&fixture.bob).await, [owned_rule]);
    let nobody = fixture.world.user("nobody").await;
    assert!(
        fixture.listed(&nobody).await.is_empty(),
        "nobody sees no rule"
    );
}

#[tokio::test]
async fn rules_are_edited_and_deleted_by_the_author_or_a_host_owner() {
    let fixture = fixture().await;
    let owned = fixture
        .create(
            &fixture.ada,
            json!({ "kind": "owned" }),
            json!({ "kind": "ignore" }),
        )
        .await;
    // Bob sees the package-wide rule because it hides a package on web-02, but it is not his.
    let reason = json!({ "reason": "waiting for the next release" });
    let refused = fixture
        .change(&fixture.bob, Method::PATCH, &owned, Some(reason.clone()))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
    let refused = fixture
        .change(&fixture.bob, Method::DELETE, &owned, None)
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);

    // A rule on web-02 is Ada's, but Bob owns web-02 too.
    let on_web_02 = fixture
        .create(
            &fixture.ada,
            json!({ "kind": "host", "host_id": fixture.web_02.id }),
            json!({ "kind": "ignore" }),
        )
        .await;
    let edited = fixture
        .change(&fixture.bob, Method::PATCH, &on_web_02, Some(reason))
        .await;
    assert_eq!(edited.ok()["reason"], "waiting for the next release");

    let pinned = json!({ "effect": { "kind": "pin", "range": "1.*" }, "reason": "" });
    let edited = fixture
        .change(&fixture.ada, Method::PATCH, &on_web_02, Some(pinned))
        .await
        .ok();
    assert_eq!(edited["effect"], json!({ "kind": "pin", "range": "1.*" }));
    assert_eq!(edited["reason"], Value::Null);

    for rule in [&on_web_02, &owned] {
        let deleted = fixture
            .change(&fixture.ada, Method::DELETE, rule, None)
            .await;
        assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.text);
    }
    assert!(fixture.hidden_everywhere().await.is_empty());
    assert!(fixture.listed(&fixture.ada).await.is_empty());
}

#[tokio::test]
async fn a_personal_api_token_may_create_a_rule() {
    let fixture = fixture().await;
    let body = json!({
        "ecosystem": "deb",
        "package": "curl",
        "scope": { "kind": "host", "host_id": fixture.web_01.id },
        "effect": { "kind": "ignore" },
    });
    let reply = fixture
        .world
        .send(
            Some(Auth::ApiToken(&fixture.ada)),
            Method::POST,
            "/api/v1/rules",
            Some(body),
        )
        .await;
    assert_eq!(reply.ok()["author"]["name"], "ada");
}
