use std::io::Write;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use flate2::Compression;
use flate2::write::GzEncoder;
use http_body_util::BodyExt;
use priscus_server::auth::{Access, create_host, create_user, token};
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::{AppState, app, now};
use serde_json::{Value, json};
use tower::ServiceExt;

const HOST_NAME: &str = "web-01";

struct Fixture {
    app: Router,
    db: Arc<Db>,
    host_id: i64,
    host_token: String,
}

async fn fixture() -> Fixture {
    let db = Db::open_memory().unwrap();
    let (host_id, host_token) = db
        .write(|conn| {
            let owner = create_user(conn, "ada@example.com", "Ada", "unused", false, now())?;
            create_host(conn, HOST_NAME, owner, Access::Owned, now())
        })
        .await
        .unwrap();
    let app = app(AppState::new(db.clone(), Config::default()));
    Fixture {
        app,
        db,
        host_id,
        host_token,
    }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn report(generated_at: &str, sources: Vec<Value>, errors: Vec<Value>) -> Value {
    json!({
        "format": 1,
        "agent_version": "0.1.0",
        "generated_at": generated_at,
        "host": {
            "hostname": "web-01.example.com",
            "environment": "cloud",
            "arch": "amd64",
            "os": { "id": "debian", "version_id": "13", "name": "Debian GNU/Linux 13 (trixie)" },
            "kernel": { "running": "6.12.9", "installed": ["6.12.9", "6.12.12"] },
            "reboot_required": true
        },
        "sources": sources,
        "errors": errors,
    })
}

fn source(kind: &str, ecosystem: &str, location: &str, packages: &[(&str, &str)]) -> Value {
    json!({
        "kind": kind,
        "ecosystem": ecosystem,
        "location": location,
        "read_from": location,
        "packages": packages
            .iter()
            .map(|(name, version)| json!({ "name": name, "version": version }))
            .collect::<Vec<_>>(),
    })
}

fn container_source(name: &str, ecosystem: &str, packages: &[(&str, &str)]) -> Value {
    let mut source = source("container", ecosystem, "/", packages);
    source["container"] = json!({ "name": name, "id": "4f1c", "image": "ghcr.io/acme/wiki:2.3", "runtime": "podman" });
    source
}

fn broken(mut source: Value, error: &str) -> Value {
    source["error"] = json!(error);
    source["packages"] = json!([]);
    source
}

fn request(host_token: &str, body: Vec<u8>, gzipped: bool) -> Request<Body> {
    let mut request = Request::post("/api/v1/reports")
        .header(header::AUTHORIZATION, format!("Bearer {host_token}"))
        .header(header::CONTENT_TYPE, "application/json");
    if gzipped {
        request = request.header(header::CONTENT_ENCODING, "gzip");
    }
    request.body(Body::from(body)).unwrap()
}

async fn send(fixture: &Fixture, body: &Value, gzipped: bool) -> Response<Body> {
    let bytes = serde_json::to_vec(body).unwrap();
    let bytes = if gzipped { gzip(&bytes) } else { bytes };
    let request = request(&fixture.host_token, bytes, gzipped);
    fixture.app.clone().oneshot(request).await.unwrap()
}

async fn json_body(response: Response<Body>) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn accepted(fixture: &Fixture, body: &Value, gzipped: bool) {
    let response = send(fixture, body, gzipped).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await, json!({ "host": HOST_NAME }));
}

async fn rejected(fixture: &Fixture, body: &Value) -> (StatusCode, Value) {
    let response = send(fixture, body, false).await;
    (response.status(), json_body(response).await)
}

/// `(kind, from, to)` of every change in the order it was recorded.
async fn changes(fixture: &Fixture) -> Vec<(String, Option<String>, Option<String>)> {
    fixture
        .db
        .read(|conn| {
            conn.prepare("SELECT kind, from_version, to_version FROM changes ORDER BY id")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect()
        })
        .await
        .unwrap()
}

fn change(
    kind: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> (String, Option<String>, Option<String>) {
    (
        kind.to_owned(),
        from.map(str::to_owned),
        to.map(str::to_owned),
    )
}

/// `"<package> <version>"` of the installed rows in the source at `location`, sorted.
async fn installed(fixture: &Fixture, location: &str) -> Vec<String> {
    let location = location.to_owned();
    fixture
        .db
        .read(move |conn| {
            conn.prepare(
                "SELECT p.name || ' ' || i.version FROM installed i
                 JOIN packages p ON p.id = i.package_id
                 JOIN sources s ON s.id = i.source_id
                 WHERE s.location = ?1 ORDER BY 1",
            )?
            .query_map([location], |row| row.get(0))?
            .collect()
        })
        .await
        .unwrap()
}

async fn count(fixture: &Fixture, query: &'static str) -> i64 {
    fixture
        .db
        .read(move |conn| conn.query_row(query, [], |row| row.get(0)))
        .await
        .unwrap()
}

#[tokio::test]
async fn first_report_stores_sources_and_packages_and_records_source_added() {
    let fixture = fixture().await;
    let body = report(
        "2026-12-06T10:00:00Z",
        vec![
            source(
                "system",
                "deb",
                "/",
                &[("curl", "8.0-1"), ("libc6", "2.36")],
            ),
            source(
                "app",
                "pypi",
                "/srv/blog",
                &[("Flask", "3.0.1"), ("typing_extensions", "4.9.0")],
            ),
            container_source("wiki", "apk", &[("musl", "1.2.5-r8")]),
        ],
        vec![],
    );
    accepted(&fixture, &body, true).await;

    assert_eq!(
        installed(&fixture, "/").await,
        ["curl 8.0-1", "libc6 2.36", "musl 1.2.5-r8"]
    );
    assert_eq!(
        installed(&fixture, "/srv/blog").await,
        ["flask 3.0.1", "typing-extensions 4.9.0"],
        "pypi names are normalized"
    );
    assert_eq!(
        changes(&fixture).await,
        vec![change("source_added", None, None); 3],
        "packages of a new source are not recorded one by one"
    );
    let (environment, kernel_latest, reboot_required, errors): (String, String, bool, String) =
        fixture
            .db
            .read(|conn| {
                conn.query_row(
                    "SELECT e.name, h.kernel_latest, h.reboot_required, h.errors
                 FROM hosts h JOIN environments e ON e.id = h.environment_id",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
            })
            .await
            .unwrap();
    assert_eq!(
        (
            environment.as_str(),
            kernel_latest.as_str(),
            reboot_required,
            errors.as_str()
        ),
        ("cloud", "6.12.12", true, "[]")
    );
}

#[tokio::test]
async fn second_report_records_upgrades_removals_additions_and_source_removal() {
    let fixture = fixture().await;
    let first = report(
        "2026-12-06T10:00:00Z",
        vec![
            source("system", "deb", "/", &[("curl", "8.0-1"), ("vim", "9.0")]),
            source("app", "npm", "/srv/shop", &[("left-pad", "1.0.0")]),
            container_source("wiki", "apk", &[("musl", "1.2.5-r8")]),
        ],
        vec![],
    );
    accepted(&fixture, &first, false).await;

    let second = report(
        "2026-12-06T11:00:00Z",
        vec![
            source("system", "deb", "/", &[("curl", "8.1-1"), ("nano", "7.2")]),
            source(
                "app",
                "npm",
                "/srv/shop",
                &[("left-pad", "1.0.0"), ("left-pad-nested", "2.0.0")],
            ),
        ],
        vec![],
    );
    accepted(&fixture, &second, true).await;

    assert_eq!(installed(&fixture, "/").await, ["curl 8.1-1", "nano 7.2"]);
    let recorded = changes(&fixture).await;
    let expected = [
        change("upgraded", Some("8.0-1"), Some("8.1-1")),
        change("removed", Some("9.0"), None),
        change("added", None, Some("7.2")),
        change("added", None, Some("2.0.0")),
        change("source_removed", None, None),
    ];
    assert_eq!(recorded.len(), 3 + expected.len());
    for want in expected {
        assert!(
            recorded[3..].contains(&want),
            "missing {want:?} in {recorded:?}"
        );
    }
    assert_eq!(count(&fixture, "SELECT COUNT(*) FROM sources").await, 2);
}

#[tokio::test]
async fn a_package_going_back_to_an_older_version_is_a_downgrade() {
    let fixture = fixture().await;
    for (generated_at, version) in [
        ("2026-12-06T10:00:00Z", "3.0.1"),
        ("2026-12-06T11:00:00Z", "3.0.0"),
    ] {
        let body = report(
            generated_at,
            vec![source("app", "pypi", "/srv/blog", &[("flask", version)])],
            vec![],
        );
        accepted(&fixture, &body, false).await;
    }
    assert_eq!(
        changes(&fixture).await,
        [
            change("source_added", None, None),
            change("downgraded", Some("3.0.1"), Some("3.0.0"))
        ]
    );
}

#[tokio::test]
async fn broken_source_keeps_its_packages() {
    let fixture = fixture().await;
    let app = source("app", "npm", "/srv/shop", &[("left-pad", "1.0.0")]);
    accepted(
        &fixture,
        &report("2026-12-06T10:00:00Z", vec![app.clone()], vec![]),
        false,
    )
    .await;

    let broken = broken(app, "permission denied: /srv/shop/node_modules");
    accepted(
        &fixture,
        &report("2026-12-06T11:00:00Z", vec![broken], vec![]),
        false,
    )
    .await;

    assert_eq!(installed(&fixture, "/srv/shop").await, ["left-pad 1.0.0"]);
    let error: Option<String> = fixture
        .db
        .read(|conn| conn.query_row("SELECT error FROM sources", [], |row| row.get(0)))
        .await
        .unwrap();
    assert_eq!(
        error.as_deref(),
        Some("permission denied: /srv/shop/node_modules")
    );
    assert_eq!(
        changes(&fixture).await,
        [change("source_added", None, None)]
    );
}

#[tokio::test]
async fn containers_collector_error_keeps_container_sources() {
    let fixture = fixture().await;
    let system = source("system", "deb", "/", &[("curl", "8.0-1")]);
    let first = report(
        "2026-12-06T10:00:00Z",
        vec![
            system.clone(),
            container_source("wiki", "apk", &[("musl", "1.2.5-r8")]),
        ],
        vec![],
    );
    accepted(&fixture, &first, false).await;

    let containers_down =
        json!({ "scope": "containers", "message": "no access to /run/docker.sock" });
    accepted(
        &fixture,
        &report("2026-12-06T11:00:00Z", vec![system], vec![containers_down]),
        false,
    )
    .await;

    assert_eq!(count(&fixture, "SELECT COUNT(*) FROM sources").await, 2);
    assert_eq!(
        changes(&fixture).await,
        vec![change("source_added", None, None); 2]
    );
}

#[tokio::test]
async fn unknown_ecosystem_is_stored_with_an_error_and_no_packages() {
    let fixture = fixture().await;
    let body = report(
        "2026-12-06T10:00:00Z",
        vec![source("app", "gem", "/srv/rails", &[("rails", "7.1.0")])],
        vec![],
    );
    accepted(&fixture, &body, false).await;

    let error: Option<String> = fixture
        .db
        .read(|conn| {
            conn.query_row(
                "SELECT error FROM sources WHERE ecosystem = 'gem'",
                [],
                |row| row.get(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(
        error.as_deref(),
        Some("ecosystem not supported by this server")
    );
    assert_eq!(count(&fixture, "SELECT COUNT(*) FROM installed").await, 0);
}

#[tokio::test]
async fn out_of_order_report_is_a_conflict() {
    let fixture = fixture().await;
    let sources = vec![source("system", "deb", "/", &[("curl", "8.0-1")])];
    accepted(
        &fixture,
        &report("2026-12-06T10:00:00Z", sources.clone(), vec![]),
        false,
    )
    .await;

    for generated_at in ["2026-12-06T09:59:59Z", "2026-12-06T10:00:00Z"] {
        let (status, body) =
            rejected(&fixture, &report(generated_at, sources.clone(), vec![])).await;
        assert_eq!(status, StatusCode::CONFLICT, "{generated_at}");
        assert_eq!(body["error"]["code"], "conflict");
    }
}

#[tokio::test]
async fn revoked_host_token_is_unauthorized() {
    let fixture = fixture().await;
    let host_id = fixture.host_id;
    fixture
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE hosts SET token_hash = NULL WHERE id = ?1",
                [host_id],
            )
        })
        .await
        .unwrap();
    let response = send(
        &fixture,
        &report("2026-12-06T10:00:00Z", vec![], vec![]),
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn user_api_token_is_unauthorized_on_reports() {
    let fixture = fixture().await;
    let api_token = token::generate(token::USER_PREFIX);
    let hash = token::hash(&api_token);
    fixture
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO user_tokens (user_id, purpose, token_hash, created_at) VALUES (1, 'api', ?1, ?2)",
                (hash, now()),
            )
        })
        .await
        .unwrap();
    let body = serde_json::to_vec(&report("2026-12-06T10:00:00Z", vec![], vec![])).unwrap();
    let response = fixture
        .app
        .clone()
        .oneshot(request(&api_token, body, false))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn decoded_body_over_64_mib_is_too_large() {
    let fixture = fixture().await;
    let body = gzip(&vec![b' '; (64 << 20) + 1]);
    let request = request(&fixture.host_token, body, true);
    let response = fixture.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn unsupported_format_is_rejected_with_the_supported_one_named() {
    let fixture = fixture().await;
    let mut body = report("2026-12-06T10:00:00Z", vec![], vec![]);
    body["format"] = json!(2);
    body["host"] = json!("a shape format 1 cannot parse");
    let (status, body) = rejected(&fixture, &body).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(body["error"]["code"], "unsupported_format");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("format 1")
    );
}

#[tokio::test]
async fn a_format_0_report_is_stored_like_a_current_one() {
    let fixture = fixture().await;
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/reports/synthetic-v0.json"
    );
    let mut body: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    body["host"]["hostname"] = json!("web-01.example.com");

    accepted(&fixture, &body, false).await;

    assert_eq!(count(&fixture, "SELECT COUNT(*) FROM installed").await, 3);
    let kernel: String = fixture
        .db
        .read(|conn| conn.query_row("SELECT kernel_running FROM hosts", [], |row| row.get(0)))
        .await
        .unwrap();
    assert_eq!(kernel, "6.12.9-amd64");
    let version: String = fixture
        .db
        .read(|conn| {
            conn.query_row(
                "SELECT version FROM installed i JOIN packages p ON p.id = i.package_id WHERE p.name = 'curl'",
                [],
                |row| row.get(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(version, "8.11.1-1");
}

#[tokio::test]
async fn too_long_package_name_is_a_bad_request() {
    let fixture = fixture().await;
    let name = "n".repeat(257);
    let body = report(
        "2026-12-06T10:00:00Z",
        vec![source("system", "deb", "/", &[(&name, "1")])],
        vec![],
    );
    let (status, body) = rejected(&fixture, &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"]["message"],
        "sources[0].packages[0].name is 257 bytes, the limit is 256"
    );
    assert_eq!(count(&fixture, "SELECT COUNT(*) FROM sources").await, 0);
}

#[tokio::test]
#[ignore = "timing check, run with --release --ignored --nocapture"]
async fn ingesting_5000_packages_is_fast() {
    let fixture = fixture().await;
    let names: Vec<String> = (0..5000).map(|i| format!("package-{i}")).collect();
    let versioned = |version: &str| -> Value {
        let packages: Vec<(&str, &str)> =
            names.iter().map(|name| (name.as_str(), version)).collect();
        source("system", "deb", "/", &packages)
    };
    accepted(
        &fixture,
        &report("2026-12-06T10:00:00Z", vec![versioned("1.0")], vec![]),
        true,
    )
    .await;

    let second = report("2026-12-06T11:00:00Z", vec![versioned("1.1")], vec![]);
    let bytes = gzip(&serde_json::to_vec(&second).unwrap());
    let started = std::time::Instant::now();
    let response = fixture
        .app
        .clone()
        .oneshot(request(&fixture.host_token, bytes, true))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    println!(
        "ingest of 5000 upgraded packages took {} ms",
        started.elapsed().as_millis()
    );
}

#[tokio::test]
async fn l4_deb_drift_comes_from_the_host_candidate_on_ingest() {
    let fixture = fixture().await;
    let mut deb = source(
        "system",
        "deb",
        "/",
        &[("curl", "8.11.1-1"), ("bash", "5.2.37-1")],
    );
    deb["packages"][0]["candidate"] = json!("8.11.1-1+deb13u1");
    deb["packages"][1]["candidate"] = json!("5.2.37-1");
    accepted(
        &fixture,
        &report("2026-12-06T10:00:00Z", vec![deb], vec![]),
        true,
    )
    .await;

    let drift: Vec<(String, String)> = fixture
        .db
        .read(|conn| {
            conn.prepare(
                "SELECT p.name, i.drift FROM installed i
                 JOIN packages p ON p.id = i.package_id ORDER BY p.name",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
        })
        .await
        .unwrap();
    assert_eq!(
        drift,
        [
            ("bash".into(), "current".into()),
            ("curl".into(), "patch".into())
        ]
    );
}
