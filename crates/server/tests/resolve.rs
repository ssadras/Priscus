use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::drift::{self, Scope};
use priscus_server::ecosystem::upstream::Http;
use priscus_server::resolve::Resolver;
use rusqlite::{Connection, named_params};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/registry/");
const FIXTURE_ETAG: &str = "\"fixture\"";
const NOW: i64 = 1_800_000_000;
const CACHE_TTL_SECS: i64 = 12 * 3600;
const FIRST_RETRY_SECS: i64 = 15 * 60;

struct Hit {
    package: String,
    conditional: bool,
}

type Hits = Arc<Mutex<Vec<Hit>>>;

/// Serves `testdata/registry/{pypi,npm}/` like the real registries, plus a 500 for `broken`.
fn registry_router(hits: Hits) -> Router {
    async fn pypi(
        State(hits): State<Hits>,
        Path(name): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        answer(&hits, "pypi", &name, &headers)
    }
    async fn npm(
        State(hits): State<Hits>,
        Path(name): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        answer(&hits, "npm", &name, &headers)
    }
    Router::new()
        .route("/pypi/{name}/json", get(pypi))
        .route("/npm/{name}", get(npm))
        .with_state(hits)
}

fn answer(hits: &Hits, registry: &str, name: &str, headers: &HeaderMap) -> Response {
    let conditional = headers.get(header::IF_NONE_MATCH).is_some();
    hits.lock().unwrap().push(Hit {
        package: format!("{registry}/{name}"),
        conditional,
    });
    if name == "broken" {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let file = format!("{FIXTURES}{registry}/{}.json", name.replace('/', "%2F"));
    let Ok(body) = std::fs::read_to_string(file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if headers
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v == FIXTURE_ETAG)
    {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    ([(header::ETAG, FIXTURE_ETAG)], body).into_response()
}

struct Setup {
    db: Arc<Db>,
    resolver: Resolver,
    hits: Hits,
}

impl Setup {
    /// Two hosts sharing flask and requests, one with a deb source, and two failing packages.
    async fn new() -> Setup {
        let hits = Hits::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(axum::serve(listener, registry_router(hits.clone())).into_future());

        let db = Db::open_memory().unwrap();
        db.write(|conn| {
            let alpha = add_host(conn, "alpha")?;
            let pypi = add_source(conn, alpha, "app", "pypi", Some(r#"{"python":"3.12"}"#))?;
            add_installed(conn, pypi, "pypi", "flask", "2.3.3", None, None)?;
            add_installed(conn, pypi, "pypi", "requests", "2.31.0", None, None)?;
            add_installed(conn, pypi, "pypi", "broken", "1.0", None, None)?;
            add_installed(conn, pypi, "pypi", "missing", "1.0", None, None)?;
            let npm = add_source(conn, alpha, "app", "npm", None)?;
            add_installed(conn, npm, "npm", "express", "4.17.1", None, Some(true))?;
            add_installed(
                conn,
                npm,
                "npm",
                "@types/node",
                "20.11.0",
                None,
                Some(false),
            )?;
            let deb = add_source(conn, alpha, "system", "deb", None)?;
            add_installed(
                conn,
                deb,
                "deb",
                "bash",
                "5.2.15-2",
                Some("5.2.15-2+b8"),
                None,
            )?;

            let beta = add_host(conn, "beta")?;
            let pypi = add_source(conn, beta, "app", "pypi", Some(r#"{"python":"3.8"}"#))?;
            add_installed(conn, pypi, "pypi", "flask", "3.0.0", None, None)?;
            add_installed(conn, pypi, "pypi", "requests", "2.31.0", None, None)?;
            Ok(())
        })
        .await
        .unwrap();

        let config = Config::parse(
            "[resolver]\nallow_private_repos = true\n[resolver.limits]\npypi = { rps = 1000, concurrency = 4 }\nnpm = { rps = 1000, concurrency = 4 }",
        )
        .unwrap();
        let mut http = Http::new(&config.resolver).unwrap();
        http.pypi_url = base.clone();
        http.npm_url = format!("{base}/npm");
        let resolver = Resolver::new(db.clone(), &config, http);
        Setup { db, resolver, hits }
    }

    fn hits_for(&self, package: &str) -> usize {
        let hits = self.hits.lock().unwrap();
        hits.iter().filter(|hit| hit.package == package).count()
    }

    fn conditional_hits(&self) -> usize {
        let hits = self.hits.lock().unwrap();
        hits.iter().filter(|hit| hit.conditional).count()
    }

    fn total_hits(&self) -> usize {
        self.hits.lock().unwrap().len()
    }

    async fn installed(&self, host: &str, package: &str) -> Installed {
        let (host, package) = (host.to_owned(), package.to_owned());
        self.db
            .read(move |conn| {
                conn.query_row(
                    "SELECT i.latest, i.latest_in_major, i.releases_behind, i.drift, i.counted
                     FROM installed i
                     JOIN sources s ON s.id = i.source_id
                     JOIN hosts h ON h.id = s.host_id
                     JOIN packages p ON p.id = i.package_id
                     WHERE h.name = :host AND p.name = :package",
                    named_params! { ":host": host, ":package": package },
                    |row| {
                        Ok(Installed {
                            latest: row.get(0)?,
                            latest_in_major: row.get(1)?,
                            releases_behind: row.get(2)?,
                            drift: row.get(3)?,
                            counted: row.get(4)?,
                        })
                    },
                )
            })
            .await
            .unwrap()
    }

    async fn upstream(&self, package: &str) -> Upstream {
        let package = package.to_owned();
        self.db
            .read(move |conn| {
                conn.query_row(
                    "SELECT u.status, u.error, u.releases IS NOT NULL, u.failures, u.next_check_at
                     FROM upstream u JOIN packages p ON p.id = u.package_id
                     WHERE p.name = :package",
                    named_params! { ":package": package },
                    |row| {
                        Ok(Upstream {
                            status: row.get(0)?,
                            error: row.get(1)?,
                            has_releases: row.get(2)?,
                            failures: row.get(3)?,
                            next_check_at: row.get(4)?,
                        })
                    },
                )
            })
            .await
            .unwrap()
    }
}

struct Installed {
    latest: Option<String>,
    latest_in_major: Option<String>,
    releases_behind: Option<i64>,
    drift: String,
    counted: bool,
}

struct Upstream {
    status: String,
    error: Option<String>,
    has_releases: bool,
    failures: i64,
    next_check_at: i64,
}

fn add_host(conn: &Connection, name: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "INSERT INTO hosts (name, access, created_at) VALUES (:name, 'public', 0) RETURNING id",
        named_params! { ":name": name },
        |row| row.get(0),
    )
}

fn add_source(
    conn: &Connection,
    host: i64,
    kind: &str,
    ecosystem: &str,
    channel: Option<&str>,
) -> rusqlite::Result<i64> {
    conn.query_row(
        "INSERT INTO sources (host_id, kind, ecosystem, location, read_from, channel, first_seen_at, last_seen_at)
         VALUES (:host, :kind, :ecosystem, '/', 'test', :channel, 0, 0) RETURNING id",
        named_params! { ":host": host, ":kind": kind, ":ecosystem": ecosystem, ":channel": channel },
        |row| row.get(0),
    )
}

fn add_installed(
    conn: &Connection,
    source: i64,
    ecosystem: &str,
    name: &str,
    version: &str,
    candidate: Option<&str>,
    direct: Option<bool>,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO packages (ecosystem, name) VALUES (:ecosystem, :name)
         ON CONFLICT (ecosystem, name) DO NOTHING",
        named_params! { ":ecosystem": ecosystem, ":name": name },
    )?;
    conn.execute(
        "INSERT INTO installed (source_id, package_id, version, candidate, direct, first_seen_at)
         SELECT :source, id, :version, :candidate, :direct, 0
         FROM packages WHERE ecosystem = :ecosystem AND name = :name",
        named_params! {
            ":source": source, ":ecosystem": ecosystem, ":name": name,
            ":version": version, ":candidate": candidate, ":direct": direct,
        },
    )?;
    Ok(())
}

#[tokio::test]
async fn l1_one_fetch_per_package_across_hosts() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    assert_eq!(setup.hits_for("pypi/flask"), 1, "flask is on two hosts");
    assert_eq!(
        setup.hits_for("pypi/requests"),
        1,
        "requests is on two hosts"
    );
    // flask, requests, broken, missing, express and @types/node
    assert_eq!(setup.total_hits(), 6);
    for host in ["alpha", "beta"] {
        assert_ne!(
            setup.installed(host, "flask").await.drift,
            "unknown",
            "{host}"
        );
    }
}

#[tokio::test]
async fn l2_prereleases_are_ignored_for_stable_installs() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    let flask = setup.installed("alpha", "flask").await;
    assert_eq!(
        flask.latest.as_deref(),
        Some("3.1.3"),
        "3.2.0rc1 is newer but a pre-release"
    );
    assert_eq!(flask.drift, "major");
    assert_eq!(
        flask.latest_in_major, None,
        "2.3.3 is already the newest 2.x"
    );
    assert_eq!(flask.releases_behind, Some(4));
    assert!(flask.counted);
}

#[tokio::test]
async fn pypi_hides_releases_the_source_python_cannot_install() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    // Python 3.8: flask 3.1 and requests 2.32.5 need 3.9, and 2.32.0 and 2.32.1 are yanked.
    let flask = setup.installed("beta", "flask").await;
    assert_eq!(flask.latest.as_deref(), Some("3.0.3"));
    assert_eq!(flask.drift, "patch");
    let requests = setup.installed("beta", "requests").await;
    assert_eq!(requests.latest.as_deref(), Some("2.32.3"));
    assert_eq!(requests.releases_behind, Some(1));
    let requests = setup.installed("alpha", "requests").await;
    assert_eq!(requests.latest.as_deref(), Some("2.34.2"));
    assert_eq!(requests.releases_behind, Some(3));
}

#[tokio::test]
async fn npm_follows_the_latest_tag_and_skips_transitive_dependencies() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    let express = setup.installed("alpha", "express").await;
    assert_eq!(express.latest.as_deref(), Some("5.3.0"));
    assert_eq!(express.latest_in_major.as_deref(), Some("4.22.3"));
    assert!(express.counted);
    let types = setup.installed("alpha", "@types/node").await;
    assert_eq!(types.latest.as_deref(), Some("26.6.11"));
    assert_eq!(types.drift, "major");
    assert!(!types.counted, "direct = false");
}

#[tokio::test]
async fn l3_second_cycle_within_the_ttl_makes_no_requests() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();
    let after_first = setup.total_hits();

    let (checked, _) = setup.resolver.cycle(NOW + 60).await.unwrap();

    assert_eq!(checked, 0);
    assert_eq!(setup.total_hits(), after_first);
}

#[tokio::test]
async fn l3_expired_answers_are_revalidated_with_their_etag() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();
    let later = NOW + CACHE_TTL_SECS + 1;

    setup.resolver.cycle(later).await.unwrap();

    // flask, requests, express and @types/node answered 304; the two failing packages have no etag.
    assert_eq!(setup.conditional_hits(), 4);
    assert_eq!(setup.hits_for("pypi/flask"), 2);
    let flask = setup.upstream("flask").await;
    assert_eq!(flask.status, "ok");
    assert!(flask.has_releases, "releases survive a 304");
    assert_eq!(flask.next_check_at, later + CACHE_TTL_SECS);
    assert_eq!(
        setup.installed("alpha", "flask").await.latest.as_deref(),
        Some("3.1.3")
    );
}

#[tokio::test]
async fn l4_deb_candidate_is_the_latest_without_a_request() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();
    // Ingest recomputes a host's rows; the resolver only touches packages it fetched.
    setup
        .db
        .write(|conn| drift::recompute(conn, Scope::Host(1), NOW))
        .await
        .unwrap();

    let bash = setup.installed("alpha", "bash").await;
    assert_eq!(bash.latest.as_deref(), Some("5.2.15-2+b8"));
    assert_eq!(bash.drift, "patch");
    assert_eq!(bash.releases_behind, None);
    assert_eq!(setup.hits_for("deb/bash"), 0);
    assert_eq!(
        setup.total_hits(),
        6,
        "only the registry packages were fetched"
    );
}

#[tokio::test]
async fn a_registry_500_degrades_one_package_only() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    let broken = setup.upstream("broken").await;
    assert_eq!(broken.status, "error");
    assert!(broken.error.is_some_and(|e| e.contains("500")));
    assert!(!broken.has_releases);
    assert_eq!(broken.failures, 1);
    assert_eq!(broken.next_check_at, NOW + FIRST_RETRY_SECS);
    assert_eq!(setup.installed("alpha", "broken").await.drift, "unknown");
    for package in ["flask", "requests", "express"] {
        assert_eq!(setup.upstream(package).await.status, "ok", "{package}");
    }
    assert_eq!(setup.installed("alpha", "express").await.drift, "major");
}

#[tokio::test]
async fn a_failing_package_is_retried_with_a_longer_backoff() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();
    let retry = NOW + FIRST_RETRY_SECS;

    setup.resolver.cycle(retry).await.unwrap();

    let broken = setup.upstream("broken").await;
    assert_eq!(broken.failures, 2);
    assert_eq!(broken.next_check_at, retry + 2 * FIRST_RETRY_SECS);
    assert_eq!(setup.hits_for("pypi/broken"), 2);
    assert_eq!(
        setup.hits_for("pypi/flask"),
        1,
        "healthy packages wait for their ttl"
    );
}

#[tokio::test]
async fn a_registry_404_is_not_found() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    let missing = setup.upstream("missing").await;
    assert_eq!(missing.status, "not_found");
    assert_eq!(missing.next_check_at, NOW + CACHE_TTL_SECS);
    assert_eq!(setup.installed("alpha", "missing").await.drift, "unknown");
}

#[tokio::test]
async fn the_cycle_records_its_status() {
    let setup = Setup::new().await;
    setup.resolver.cycle(NOW).await.unwrap();

    let status: String = setup
        .db
        .read(|conn| {
            conn.query_row(
                "SELECT value FROM server_state WHERE key = 'resolver'",
                [],
                |row| row.get(0),
            )
        })
        .await
        .unwrap();
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["started_at"], NOW);
    assert_eq!(status["checked"], 6);
    assert_eq!(status["errors"], 1);
}
