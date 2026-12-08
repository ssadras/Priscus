//! Repo-index resolution (architecture 8.4): containers have no candidates, so their latest
//! versions come from the package indexes of their repositories, served here from
//! `testdata/repo/` by a local mirror.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use priscus_report::Report;
use priscus_server::auth::{Access, create_host, create_user};
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::drift::{self, Scope};
use priscus_server::ecosystem::upstream::Http;
use priscus_server::ingest::ingest;
use priscus_server::resolve::Resolver;
use rusqlite::named_params;
use serde_json::{Value, json};

const MIRROR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/repo");
const NOW: i64 = 1_800_000_000;
const CACHE_TTL_SECS: i64 = 12 * 3600;
const FIRST_RETRY_SECS: i64 = 15 * 60;

struct Hit {
    path: String,
    conditional: bool,
}

type Hits = Arc<Mutex<Vec<Hit>>>;

/// Serves `testdata/repo/` like a mirror, with an ETag per file, and a 500 under `/broken/`.
async fn mirror(State(hits): State<Hits>, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().to_owned();
    let etag = headers.get(header::IF_NONE_MATCH);
    hits.lock().unwrap().push(Hit {
        path: path.clone(),
        conditional: etag.is_some(),
    });
    if path.starts_with("/broken/") {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let Ok(body) = std::fs::read(format!("{MIRROR}{path}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let checksum = body.iter().fold(0u64, |sum, &byte| {
        sum.wrapping_mul(31).wrapping_add(u64::from(byte))
    });
    let current = format!("\"{checksum:x}\"");
    if etag.is_some_and(|sent| sent == current.as_str()) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    ([(header::ETAG, current)], body).into_response()
}

struct Setup {
    db: Arc<Db>,
    resolver: Resolver,
    hits: Hits,
    base: String,
}

impl Setup {
    async fn new() -> Setup {
        let hits = Hits::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(mirror).with_state(hits.clone());
        tokio::spawn(axum::serve(listener, app).into_future());

        let db = Db::open_memory().unwrap();
        let config = Config::parse(
            "[resolver]\nallow_private_repos = true\n[resolver.limits]\napk = { rps = 1000, concurrency = 2 }\ndeb = { rps = 1000, concurrency = 2 }",
        )
        .unwrap();
        let resolver = Resolver::new(db.clone(), &config, Http::new(&config.resolver).unwrap());
        Setup {
            db,
            resolver,
            hits,
            base,
        }
    }

    /// A host whose first report is `sources`, ingested and classified as the report route does.
    async fn report(&self, host: &str, sources: Vec<Value>) {
        let report: Report = serde_json::from_value(json!({
            "format": 1,
            "agent_version": "0.1.0",
            "generated_at": "2026-12-06T10:00:00Z",
            "host": {
                "hostname": host,
                "environment": "cloud",
                "arch": "amd64",
                "os": { "id": "debian", "version_id": "13", "name": "Debian GNU/Linux 13 (trixie)" },
                "reboot_required": false
            },
            "sources": sources,
            "errors": [],
        }))
        .unwrap();
        let host = host.to_owned();
        self.db
            .write(move |conn| {
                let owner = create_user(
                    conn,
                    &format!("{host}@example.com"),
                    &host,
                    "unused",
                    false,
                    0,
                )?;
                let (host_id, _) = create_host(conn, &host, owner, Access::Owned, 0)?;
                ingest(conn, host_id, &report, NOW).expect("ingesting the report");
                drift::recompute(conn, Scope::Host(host_id), NOW)
            })
            .await
            .unwrap();
    }

    fn apk_container(&self, name: &str, packages: &[(&str, &str)]) -> Value {
        let repos = ["main", "community"]
            .map(|repo| json!({ "uri": format!("{}/alpine/v3.21/{repo}", self.base) }));
        container(name, "apk", json!(repos), packages)
    }

    fn deb_container(&self, name: &str, packages: &[(&str, &str)]) -> Value {
        let repos = ["trixie", "trixie-updates"].map(|suite| {
            json!({ "uri": format!("{}/debian", self.base), "suite": suite, "components": ["main"] })
        });
        container(name, "deb", json!(repos), packages)
    }

    fn hits_for(&self, path: &str) -> usize {
        let hits = self.hits.lock().unwrap();
        hits.iter().filter(|hit| hit.path == path).count()
    }

    fn conditional_hits(&self) -> usize {
        let hits = self.hits.lock().unwrap();
        hits.iter().filter(|hit| hit.conditional).count()
    }

    fn total_hits(&self) -> usize {
        self.hits.lock().unwrap().len()
    }

    async fn latest(&self, host: &str, container: &str, package: &str) -> (Option<String>, String) {
        let (host, container, package) =
            (host.to_owned(), container.to_owned(), package.to_owned());
        self.db
            .read(move |conn| {
                conn.query_row(
                    "SELECT i.latest, i.drift
                     FROM installed i
                     JOIN sources s ON s.id = i.source_id
                     JOIN hosts h ON h.id = s.host_id
                     JOIN packages p ON p.id = i.package_id
                     WHERE h.name = :host AND s.container = :container AND p.name = :package",
                    named_params! { ":host": host, ":container": container, ":package": package },
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
            })
            .await
            .unwrap()
    }

    async fn index(&self, url_suffix: &str) -> StoredIndex {
        let pattern = format!("%{url_suffix}");
        self.db
            .read(move |conn| {
                conn.query_row(
                    "SELECT status, error, failures, next_check_at,
                            (SELECT count(*) FROM repo_index_entries WHERE index_id = repo_indexes.id)
                     FROM repo_indexes WHERE url LIKE :pattern",
                    named_params! { ":pattern": pattern },
                    |row| {
                        Ok(StoredIndex {
                            status: row.get(0)?,
                            error: row.get(1)?,
                            failures: row.get(2)?,
                            next_check_at: row.get(3)?,
                            entries: row.get(4)?,
                        })
                    },
                )
            })
            .await
            .unwrap()
    }
}

struct StoredIndex {
    status: String,
    error: Option<String>,
    failures: i64,
    next_check_at: i64,
    entries: i64,
}

fn container(name: &str, ecosystem: &str, repos: Value, packages: &[(&str, &str)]) -> Value {
    json!({
        "kind": "container",
        "ecosystem": ecosystem,
        "location": "/",
        "container": { "name": name, "id": "4f1c", "image": "ghcr.io/acme/app:2.3", "runtime": "podman" },
        "read_from": "/lib/apk/db/installed",
        "channel": { "repos": repos },
        "packages": packages
            .iter()
            .map(|(name, version)| json!({ "name": name, "version": version }))
            .collect::<Vec<_>>(),
    })
}

fn deb_system_source(packages: &[(&str, &str, &str)]) -> Value {
    json!({
        "kind": "system",
        "ecosystem": "deb",
        "location": "/",
        "read_from": "/var/lib/dpkg/status",
        "channel": { "repos": [] },
        "packages": packages
            .iter()
            .map(|(name, version, candidate)| json!({ "name": name, "version": version, "candidate": candidate }))
            .collect::<Vec<_>>(),
    })
}

fn latest(version: &str, drift: &str) -> (Option<String>, String) {
    (Some(version.to_owned()), drift.to_owned())
}

#[tokio::test]
async fn l4_one_index_fetch_serves_many_containers() {
    let setup = Setup::new().await;
    setup
        .report(
            "alpha",
            vec![
                setup.apk_container(
                    "wiki",
                    &[
                        ("musl", "1.2.5-r8"),
                        ("zlib", "1.3.1-r1"),
                        ("custom", "1.0"),
                    ],
                ),
                setup.apk_container("cache", &[("musl", "1.2.5-r9"), ("busybox", "1.37.0-r10")]),
            ],
        )
        .await;
    setup
        .report(
            "beta",
            vec![setup.apk_container("proxy", &[("musl", "1.2.5-r8")])],
        )
        .await;

    let (checked, errors) = setup.resolver.cycle(NOW).await.unwrap();

    assert_eq!((checked, errors), (2, 0), "two indexes, no failures");
    for repo in ["main", "community"] {
        let path = format!("/alpine/v3.21/{repo}/x86_64/APKINDEX.tar.gz");
        assert_eq!(
            setup.hits_for(&path),
            1,
            "{path} fetched once for 3 containers"
        );
    }
    assert_eq!(
        setup.latest("alpha", "wiki", "musl").await,
        latest("1.2.5-r9", "patch")
    );
    assert_eq!(
        setup.latest("alpha", "wiki", "zlib").await,
        latest("1.3.1-r3", "patch"),
        "community lists a newer zlib than main"
    );
    assert_eq!(
        setup.latest("alpha", "cache", "musl").await,
        latest("1.2.5-r9", "current")
    );
    assert_eq!(
        setup.latest("alpha", "cache", "busybox").await,
        latest("1.37.0-r12", "patch")
    );
    assert_eq!(
        setup.latest("beta", "proxy", "musl").await,
        latest("1.2.5-r9", "patch")
    );
    assert_eq!(
        setup.latest("alpha", "wiki", "custom").await,
        (None, "unknown".to_owned()),
        "a package no index lists has no latest"
    );
}

#[tokio::test]
async fn deb_container_reads_release_then_the_listed_packages_file() {
    let setup = Setup::new().await;
    setup
        .report(
            "alpha",
            vec![setup.deb_container(
                "app",
                &[
                    ("curl", "8.14.1-2"),
                    ("openssl", "3.5.0-1"),
                    ("libc6", "2.40-1"),
                    ("zlib1g", "1:1.3.dfsg+really1.3.1-1+b1"),
                ],
            )],
        )
        .await;

    let (checked, errors) = setup.resolver.cycle(NOW).await.unwrap();

    assert_eq!((checked, errors), (2, 0));
    assert_eq!(setup.hits_for("/debian/dists/trixie/InRelease"), 1);
    assert_eq!(
        setup.hits_for("/debian/dists/trixie/main/binary-amd64/Packages.gz"),
        1,
        "gzip is preferred when the Release file lists both"
    );
    assert_eq!(
        setup.hits_for("/debian/dists/trixie/main/binary-amd64/Packages.xz"),
        0
    );
    assert_eq!(
        setup.hits_for("/debian/dists/trixie-updates/InRelease"),
        1,
        "a suite without InRelease is tried first with it"
    );
    assert_eq!(setup.hits_for("/debian/dists/trixie-updates/Release"), 1);
    assert_eq!(
        setup.hits_for("/debian/dists/trixie-updates/main/binary-amd64/Packages.xz"),
        1,
        "xz is used when it is all the Release file lists"
    );
    assert_eq!(
        setup.latest("alpha", "app", "curl").await,
        latest("8.14.1-2+deb13u1", "patch"),
        "trixie-updates is newer than trixie"
    );
    assert_eq!(
        setup.latest("alpha", "app", "openssl").await,
        latest("3.5.1-1", "patch")
    );
    assert_eq!(
        setup.latest("alpha", "app", "libc6").await,
        latest("2.41-12", "minor")
    );
    assert_eq!(
        setup.latest("alpha", "app", "zlib1g").await,
        latest("1:1.3.dfsg+really1.3.1-1+b1", "current")
    );
}

#[tokio::test]
async fn l4_sources_with_candidates_fetch_no_index() {
    let setup = Setup::new().await;
    setup
        .report(
            "alpha",
            vec![deb_system_source(&[("bash", "5.2.15-2", "5.2.37-2")])],
        )
        .await;

    let (checked, _) = setup.resolver.cycle(NOW).await.unwrap();

    assert_eq!(checked, 0);
    assert_eq!(setup.total_hits(), 0, "the host's candidate is the latest");
}

#[tokio::test]
async fn ingest_uses_a_stored_index_and_a_new_package_refetches_it() {
    let setup = Setup::new().await;
    setup
        .report(
            "alpha",
            vec![setup.apk_container("wiki", &[("musl", "1.2.5-r8")])],
        )
        .await;
    setup.resolver.cycle(NOW).await.unwrap();
    let after_first = setup.total_hits();

    setup
        .report(
            "beta",
            vec![setup.apk_container("proxy", &[("musl", "1.2.5-r7")])],
        )
        .await;
    assert_eq!(
        setup.latest("beta", "proxy", "musl").await,
        latest("1.2.5-r9", "patch"),
        "the report is classified against the stored index, before any cycle"
    );
    setup.resolver.cycle(NOW + 60).await.unwrap();
    assert_eq!(
        setup.total_hits(),
        after_first,
        "nothing new to ask the mirrors"
    );

    setup
        .report(
            "gamma",
            vec![setup.apk_container("api", &[("musl", "1.2.5-r9"), ("nodejs", "22.12.0-r0")])],
        )
        .await;
    assert_eq!(
        setup.latest("gamma", "api", "nodejs").await,
        (None, "unknown".to_owned())
    );
    setup.resolver.cycle(NOW + 120).await.unwrap();

    assert_eq!(
        setup.hits_for("/alpine/v3.21/community/x86_64/APKINDEX.tar.gz"),
        2,
        "a package the stored answer was not asked about needs a fresh download"
    );
    assert_eq!(setup.conditional_hits(), 0, "and not a conditional one");
    assert_eq!(
        setup.latest("gamma", "api", "nodejs").await,
        latest("22.13.1-r0", "minor")
    );
}

#[tokio::test]
async fn expired_indexes_are_revalidated_with_their_etag() {
    let setup = Setup::new().await;
    setup
        .report(
            "alpha",
            vec![setup.apk_container("wiki", &[("musl", "1.2.5-r8")])],
        )
        .await;
    setup.resolver.cycle(NOW).await.unwrap();

    setup
        .resolver
        .cycle(NOW + CACHE_TTL_SECS - 1)
        .await
        .unwrap();
    assert_eq!(setup.total_hits(), 2, "still fresh");

    let later = NOW + CACHE_TTL_SECS;
    let (checked, errors) = setup.resolver.cycle(later).await.unwrap();

    assert_eq!((checked, errors), (2, 0));
    assert_eq!(
        setup.conditional_hits(),
        2,
        "both indexes were asked with If-None-Match"
    );
    let main = setup.index("/main/x86_64/APKINDEX.tar.gz").await;
    assert_eq!(main.status, "ok");
    assert_eq!(main.next_check_at, later + CACHE_TTL_SECS);
    assert_eq!(
        setup.latest("alpha", "wiki", "musl").await,
        latest("1.2.5-r9", "patch")
    );
}

#[tokio::test]
async fn a_failing_index_degrades_only_itself() {
    let setup = Setup::new().await;
    let repos = json!([
        { "uri": format!("{}/alpine/v3.21/main", setup.base) },
        { "uri": format!("{}/broken/v3.21/main", setup.base) },
        { "uri": format!("{}/alpine/v3.20/main", setup.base) },
    ]);
    setup
        .report(
            "alpha",
            vec![container("wiki", "apk", repos, &[("musl", "1.2.5-r8")])],
        )
        .await;

    let (checked, errors) = setup.resolver.cycle(NOW).await.unwrap();

    assert_eq!((checked, errors), (3, 1));
    assert_eq!(
        setup.latest("alpha", "wiki", "musl").await,
        latest("1.2.5-r9", "patch")
    );
    let broken = setup
        .index("/broken/v3.21/main/x86_64/APKINDEX.tar.gz")
        .await;
    assert_eq!(broken.status, "error");
    assert!(
        broken.error.unwrap().contains("500"),
        "names the failing status"
    );
    assert_eq!(broken.failures, 1);
    assert_eq!(broken.next_check_at, NOW + FIRST_RETRY_SECS);
    let missing = setup
        .index("/alpine/v3.20/main/x86_64/APKINDEX.tar.gz")
        .await;
    assert_eq!((missing.status.as_str(), missing.entries), ("not_found", 1));
    assert_eq!(missing.next_check_at, NOW + CACHE_TTL_SECS);

    setup.resolver.cycle(NOW + 60).await.unwrap();
    assert_eq!(
        setup.hits_for("/broken/v3.21/main/x86_64/APKINDEX.tar.gz"),
        1,
        "a failing index waits out its backoff"
    );
}

#[tokio::test]
async fn a_container_of_an_unknown_distribution_without_repos_stays_unknown() {
    let setup = Setup::new().await;
    let mut distroless = container("app", "deb", json!([]), &[("libc6", "2.36-9")]);
    distroless["channel"]["os"] =
        json!({ "id": "devuan", "version_id": "5", "name": "Distroless" });
    setup.report("alpha", vec![distroless]).await;

    let (checked, _) = setup.resolver.cycle(NOW).await.unwrap();

    assert_eq!(checked, 0, "no repositories to ask");
    assert_eq!(
        setup.latest("alpha", "app", "libc6").await,
        (None, "unknown".to_owned())
    );
}
