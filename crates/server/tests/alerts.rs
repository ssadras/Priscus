//! Acceptance check 6: each alert rule fires once per new matching drift or stale host, at its
//! chosen timing, and never for drift already reported or ruled out. Mail is delivered to a
//! small SMTP listener on 127.0.0.1, and never mentions a host the recipient cannot see (N5).

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::Method;
use common::{Account, Auth, Host, World, deb_source, report_body};
use priscus_server::alerts;
use priscus_server::auth::Access;
use priscus_server::config::Config;
use priscus_server::mail::{self, Channel, SmtpChannel};
use priscus_server::now;
use rusqlite::named_params;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// Enough after a report for immediate alerts to leave their coalescing window.
const AFTER_WINDOW: i64 = 200;

fn unix(text: &str) -> i64 {
    text.parse::<jiff::Timestamp>().unwrap().as_second()
}

struct Mail {
    recipient: String,
    subject: String,
    text: String,
    html: String,
}

struct Fixture {
    world: World,
    ada: Account,
    bob: Account,
}

impl Fixture {
    async fn new() -> Fixture {
        let world = World::new().await;
        let ada = world.user("ada").await;
        let bob = world.user("bob").await;
        Fixture { world, ada, bob }
    }

    /// Starter rules would add their own weekly mail to tests about the rules under test.
    async fn without_starter_rules(self) -> Fixture {
        self.world
            .db
            .write(|conn| conn.execute("DELETE FROM alert_rules", []))
            .await
            .unwrap();
        self
    }

    async fn host(&self, name: &str, owner: &Account, access: Access) -> Host {
        self.world.host(name, &[owner], access).await
    }

    /// A report whose `generated_at` is `minute` past 10:00, so later reports are newer.
    async fn report(&self, host: &Host, minute: u32, packages: &[(&str, &str, &str)]) {
        let generated_at = format!("2026-12-06T10:{minute:02}:00Z");
        let body = report_body(&host.name, &generated_at, vec![deb_source(packages)]);
        let reply = self
            .world
            .send(
                Some(Auth::Bearer(&host.token)),
                Method::POST,
                "/api/v1/reports",
                Some(body),
            )
            .await;
        reply.ok();
    }

    async fn add_rule(&self, owner: &Account, settings: Value) -> i64 {
        let reply = self
            .world
            .as_user(owner, Method::POST, "/api/v1/alert-rules", Some(settings))
            .await;
        reply.ok()["id"].as_i64().unwrap()
    }

    async fn dispatch(&self, at: i64) -> usize {
        let config = Config::parse("").unwrap();
        self.world
            .db
            .write(move |conn| alerts::dispatch(conn, at, &config))
            .await
            .unwrap()
    }

    async fn outbox(&self) -> Vec<Mail> {
        self.world
            .db
            .read(|conn| {
                conn.prepare(
                    "SELECT recipient, subject, body_text, body_html FROM outbox ORDER BY id",
                )?
                .query_map([], |row| {
                    Ok(Mail {
                        recipient: row.get(0)?,
                        subject: row.get(1)?,
                        text: row.get(2)?,
                        html: row.get(3)?,
                    })
                })?
                .collect()
            })
            .await
            .unwrap()
    }
}

fn rule(hosts: Value, min_drift: &str, timing: &str) -> Value {
    json!({
        "name": "test rule",
        "hosts": hosts,
        "ecosystems": [],
        "packages": [],
        "min_drift": min_drift,
        "include_stale": false,
        "timing": timing,
        "layout": "host",
        "muted_until": null,
    })
}

fn visible() -> Value {
    json!({ "kind": "visible" })
}

const CURL_MAJOR: (&str, &str, &str) = ("curl", "1.0", "2.0");
const OPENSSL_MINOR: (&str, &str, &str) = ("openssl", "1.0", "1.1");

#[tokio::test]
async fn n4_drift_that_exists_when_a_rule_is_created_never_alerts() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.world
        .report(&host, vec![deb_source(&[CURL_MAJOR])])
        .await;
    fx.add_rule(&fx.ada, rule(visible(), "minor", "immediate"))
        .await;

    assert_eq!(fx.dispatch(now() + AFTER_WINDOW).await, 0);
    assert!(fx.outbox().await.is_empty());
}

#[tokio::test]
async fn n4_a_new_gap_alerts_once_and_is_never_repeated() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[CURL_MAJOR]).await;
    fx.add_rule(&fx.ada, rule(visible(), "minor", "immediate"))
        .await;

    let reported = now();
    fx.report(&host, 1, &[CURL_MAJOR, OPENSSL_MINOR]).await;
    assert_eq!(fx.dispatch(reported + 10).await, 0, "still coalescing");
    assert_eq!(fx.dispatch(reported + AFTER_WINDOW).await, 1);
    fx.report(&host, 2, &[CURL_MAJOR, OPENSSL_MINOR]).await;
    assert_eq!(fx.dispatch(reported + 2 * AFTER_WINDOW).await, 0);

    let mail = fx.outbox().await;
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].recipient, "ada@example.com");
    assert!(
        mail[0].subject.contains("openssl on web-01"),
        "{}",
        mail[0].subject
    );
    assert!(!mail[0].text.contains("curl"), "{}", mail[0].text);
}

#[tokio::test]
async fn n4_one_report_with_many_gaps_sends_one_email() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[]).await;
    fx.add_rule(&fx.ada, rule(visible(), "patch", "immediate"))
        .await;

    let reported = now();
    fx.report(
        &host,
        1,
        &[CURL_MAJOR, OPENSSL_MINOR, ("zlib", "1.0", "1.0.1")],
    )
    .await;
    assert_eq!(fx.dispatch(reported + AFTER_WINDOW).await, 1);

    let mail = fx.outbox().await;
    assert_eq!(mail.len(), 1);
    assert!(
        mail[0].subject.contains("3 new alerts"),
        "{}",
        mail[0].subject
    );
    for package in ["curl", "openssl", "zlib"] {
        assert!(
            mail[0].text.contains(package),
            "{package} in {}",
            mail[0].text
        );
        assert!(
            mail[0].html.contains(package),
            "{package} in {}",
            mail[0].html
        );
    }
}

#[tokio::test]
async fn n4_drift_a_rule_ignores_never_alerts() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[]).await;
    fx.world
        .as_user(
            &fx.ada,
            Method::POST,
            "/api/v1/rules",
            Some(json!({
                "ecosystem": "deb",
                "package": "curl",
                "scope": { "kind": "owned" },
                "effect": { "kind": "ignore", "classes": null },
            })),
        )
        .await
        .ok();
    fx.add_rule(&fx.ada, rule(visible(), "patch", "immediate"))
        .await;

    let reported = now();
    fx.report(&host, 1, &[CURL_MAJOR, OPENSSL_MINOR]).await;
    fx.dispatch(reported + AFTER_WINDOW).await;

    let mail = fx.outbox().await;
    assert_eq!(mail.len(), 1);
    assert!(!mail[0].text.contains("curl"), "{}", mail[0].text);
    assert!(mail[0].text.contains("openssl"), "{}", mail[0].text);
}

#[tokio::test]
async fn n1_a_rule_matches_only_its_hosts_ecosystems_and_minimum_drift() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let watched = fx.host("watched", &fx.ada, Access::Owned).await;
    let other = fx.host("other", &fx.ada, Access::Owned).await;
    for host in [&watched, &other] {
        fx.report(host, 0, &[]).await;
    }
    let mut settings = rule(
        json!({ "kind": "chosen", "hosts": [watched.id], "environments": [] }),
        "major",
        "immediate",
    );
    settings["ecosystems"] = json!(["deb"]);
    fx.add_rule(&fx.ada, settings).await;

    let reported = now();
    for host in [&watched, &other] {
        fx.report(host, 1, &[CURL_MAJOR, OPENSSL_MINOR]).await;
    }
    fx.dispatch(reported + AFTER_WINDOW).await;

    let mail = fx.outbox().await;
    assert_eq!(mail.len(), 1);
    assert!(
        mail[0].subject.contains("curl on watched"),
        "{}",
        mail[0].subject
    );
}

#[tokio::test]
async fn n2_digests_go_out_at_the_digest_hour_in_the_users_time_zone() {
    let fx = Fixture::new().await.without_starter_rules().await;
    fx.world
        .as_user(
            &fx.ada,
            Method::PATCH,
            "/api/v1/me",
            Some(json!({ "time_zone": "Asia/Tokyo" })),
        )
        .await
        .ok();
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[]).await;
    fx.add_rule(&fx.ada, rule(visible(), "major", "daily"))
        .await;
    fx.add_rule(&fx.ada, rule(visible(), "major", "weekly"))
        .await;
    fx.report(&host, 1, &[CURL_MAJOR]).await;

    // 2030-01-01 is a Tuesday. Daily: 08:00 Tokyo is 23:00 UTC. Weekly: Monday the 7th at 08:00.
    let schedule = [
        ("2030-01-01T00:00:00Z", 0),
        ("2030-01-01T22:59:59Z", 0),
        ("2030-01-01T23:00:00Z", 1),
        ("2030-01-02T22:59:59Z", 0),
        ("2030-01-06T23:00:00Z", 1),
        ("2030-01-07T23:00:00Z", 0),
    ];
    for (at, want) in schedule {
        assert_eq!(fx.dispatch(unix(at)).await, want, "at {at}");
    }
    let mail = fx.outbox().await;
    assert_eq!(mail.len(), 2);
    assert!(mail[0].text.contains("curl"));
}

#[tokio::test]
async fn n2_a_digest_with_nothing_new_sends_nothing_and_is_rescheduled() {
    let fx = Fixture::new().await;
    let reply = fx.world.get(&fx.ada, "/api/v1/alert-rules").await.ok();
    assert_eq!(reply[0]["settings"]["name"], "Weekly summary");

    fx.dispatch(unix("2030-01-01T00:00:00Z")).await;
    assert_eq!(fx.dispatch(unix("2030-01-07T08:00:00Z")).await, 0);
    let reply = fx.world.get(&fx.ada, "/api/v1/alert-rules").await.ok();
    assert_eq!(reply[0]["next_send_at"], "2030-01-14T08:00:00Z");
}

#[tokio::test]
async fn n5_mail_never_mentions_a_host_the_recipient_can_no_longer_see() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let open = fx.host("open-host", &fx.ada, Access::Public).await;
    let closing = fx.host("closing-host", &fx.ada, Access::Public).await;
    let private = fx.host("private-host", &fx.ada, Access::Owned).await;
    for host in [&open, &closing, &private] {
        fx.report(host, 0, &[]).await;
    }
    fx.add_rule(&fx.bob, rule(visible(), "patch", "immediate"))
        .await;

    let reported = now();
    fx.report(&open, 1, &[CURL_MAJOR]).await;
    fx.report(&closing, 1, &[("zz-secret", "1.0", "2.0")]).await;
    fx.report(&private, 1, &[("zz-private", "1.0", "2.0")])
        .await;
    fx.world
        .as_user(
            &fx.ada,
            Method::PATCH,
            &format!("/api/v1/hosts/{}", closing.id),
            Some(json!({ "access": "owned" })),
        )
        .await
        .ok();
    fx.dispatch(reported + AFTER_WINDOW).await;

    let mail = fx.outbox().await;
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].recipient, format!("{}@example.com", fx.bob.name));
    for hidden in ["closing-host", "private-host", "zz-secret", "zz-private"] {
        assert!(
            !mail[0].text.contains(hidden),
            "{hidden} in {}",
            mail[0].text
        );
        assert!(
            !mail[0].html.contains(hidden),
            "{hidden} in {}",
            mail[0].html
        );
        assert!(
            !mail[0].subject.contains(hidden),
            "{hidden} in {}",
            mail[0].subject
        );
    }
    assert!(mail[0].text.contains("open-host"));
}

#[tokio::test]
async fn n5_a_host_that_becomes_hidden_before_sending_sends_nothing() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("closing-host", &fx.ada, Access::Public).await;
    fx.report(&host, 0, &[]).await;
    fx.add_rule(&fx.bob, rule(visible(), "patch", "immediate"))
        .await;
    let reported = now();
    fx.report(&host, 1, &[CURL_MAJOR]).await;
    fx.world
        .as_user(
            &fx.ada,
            Method::PATCH,
            &format!("/api/v1/hosts/{}", host.id),
            Some(json!({ "access": "owned" })),
        )
        .await
        .ok();

    assert_eq!(fx.dispatch(reported + AFTER_WINDOW).await, 0);
    assert!(fx.outbox().await.is_empty());
}

#[tokio::test]
async fn n4_a_stale_host_alerts_once_per_period_of_silence() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[]).await;
    let mut settings = rule(visible(), "major", "immediate");
    settings["include_stale"] = json!(true);
    fx.add_rule(&fx.ada, settings).await;

    let silent_since = now() - 3 * 86400;
    let host_id = host.id;
    let match_stale = |at: i64| {
        let db = fx.world.db.clone();
        async move {
            db.write(move |conn| alerts::match_stale(conn, at - 86400, at))
                .await
                .unwrap();
        }
    };
    fx.world
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE hosts SET last_report_at = :at WHERE id = :id",
                named_params! { ":at": silent_since, ":id": host_id },
            )
        })
        .await
        .unwrap();

    // The first 15-minute check after a baseline-less rule creation finds the episode.
    let first_check = now();
    match_stale(first_check).await;
    match_stale(first_check + 900).await;
    assert_eq!(fx.dispatch(first_check + AFTER_WINDOW).await, 1);
    assert_eq!(fx.dispatch(first_check + 2 * AFTER_WINDOW).await, 0);
    assert!(
        fx.outbox().await[0]
            .subject
            .contains("web-01 has stopped reporting")
    );

    // The host reports again, then falls silent again: a new episode.
    fx.report(&host, 1, &[]).await;
    let later = now() + 3 * 86400;
    match_stale(later).await;
    assert_eq!(fx.dispatch(later + AFTER_WINDOW).await, 1);
}

#[tokio::test]
async fn n6_a_muted_rule_records_matches_but_sends_nothing() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[]).await;
    let mut settings = rule(visible(), "patch", "immediate");
    settings["muted_until"] = json!("2099-01-01T00:00:00Z");
    let id = fx.add_rule(&fx.ada, settings.clone()).await;

    let reported = now();
    fx.report(&host, 1, &[CURL_MAJOR]).await;
    settings["muted_until"] = Value::Null;
    fx.world
        .as_user(
            &fx.ada,
            Method::PATCH,
            &format!("/api/v1/alert-rules/{id}"),
            Some(settings),
        )
        .await
        .ok();

    assert_eq!(fx.dispatch(reported + AFTER_WINDOW).await, 0);
}

#[tokio::test]
async fn n8_a_digest_grouped_by_package_lists_hosts_under_each_package() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let first = fx.host("host-a", &fx.ada, Access::Owned).await;
    let second = fx.host("host-b", &fx.ada, Access::Owned).await;
    for host in [&first, &second] {
        fx.report(host, 0, &[]).await;
    }
    let mut settings = rule(visible(), "patch", "immediate");
    settings["layout"] = json!("package");
    fx.add_rule(&fx.ada, settings).await;

    let reported = now();
    for host in [&first, &second] {
        fx.report(host, 1, &[CURL_MAJOR]).await;
    }
    fx.dispatch(reported + AFTER_WINDOW).await;

    let text = fx.outbox().await.remove(0).text;
    let title = text.find("curl (deb)").expect("package title");
    let (a, b) = (text.find("host-a").unwrap(), text.find("host-b").unwrap());
    assert!(title < a && title < b, "{text}");
}

#[tokio::test]
async fn n1_every_new_user_gets_the_weekly_summary_rule() {
    let fx = Fixture::new().await;
    let admin = fx.world.user("root").await;
    let id = admin.id;
    fx.world
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE users SET is_admin = 1 WHERE id = :id",
                named_params! { ":id": id },
            )
        })
        .await
        .unwrap();
    let body = json!({ "email": "eve@example.com", "name": "Eve", "is_admin": false });
    fx.world
        .as_user(&admin, Method::POST, "/api/v1/admin/users", Some(body))
        .await
        .ok();

    let starter = fx
        .world
        .db
        .read(|conn| {
            conn.query_row(
                "SELECT r.name, r.hosts, r.min_drift, r.include_stale, r.timing, r.layout
                 FROM alert_rules r JOIN users u ON u.id = r.user_id
                 WHERE u.email = 'eve@example.com'",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, bool>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
        })
        .await
        .unwrap();
    let want = ["Weekly summary", "mine", "major"].map(String::from);
    assert_eq!(
        (starter.0, starter.1, starter.2),
        (want[0].clone(), want[1].clone(), want[2].clone())
    );
    assert_eq!(
        (starter.3, starter.4.as_str(), starter.5.as_str()),
        (true, "weekly", "host")
    );
    // The CLI path goes through `create_user`, which the fixture's own users used.
    let own = fx.world.get(&fx.ada, "/api/v1/alert-rules").await.ok();
    assert_eq!(own.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn n1_users_edit_and_delete_only_their_own_rules() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let created = fx
        .world
        .send(
            Some(Auth::ApiToken(&fx.ada)),
            Method::POST,
            "/api/v1/alert-rules",
            Some(rule(visible(), "minor", "daily")),
        )
        .await;
    let id = created.ok()["id"].as_i64().unwrap();
    let path = format!("/api/v1/alert-rules/{id}");

    let mut edited = rule(json!({ "kind": "mine" }), "major", "weekly");
    edited["name"] = json!("renamed");
    let reply = fx
        .world
        .as_user(&fx.ada, Method::PATCH, &path, Some(edited.clone()))
        .await
        .ok();
    assert_eq!(reply["settings"]["name"], "renamed");
    assert_eq!(reply["settings"]["hosts"]["kind"], "mine");

    for method in [Method::PATCH, Method::DELETE] {
        let reply = fx
            .world
            .as_user(&fx.bob, method, &path, Some(edited.clone()))
            .await;
        assert_eq!(reply.status, 404, "{}", reply.text);
    }
    let reply = fx.world.as_user(&fx.ada, Method::DELETE, &path, None).await;
    assert_eq!(reply.status, 204);
    assert!(
        fx.world
            .get(&fx.ada, "/api/v1/alert-rules")
            .await
            .ok()
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn n1_invalid_rules_are_refused() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let bad = [
        json!({ "name": " " }),
        json!({ "ecosystems": ["nope"] }),
        json!({ "packages": ["deb"] }),
        json!({ "hosts": { "kind": "chosen", "hosts": [], "environments": [] } }),
        json!({ "hosts": { "kind": "chosen", "hosts": [], "environments": ["nowhere"] } }),
        json!({ "muted_until": "tomorrow" }),
    ];
    for change in bad {
        let mut settings = rule(visible(), "minor", "daily");
        for (key, value) in change.as_object().unwrap() {
            settings[key] = value.clone();
        }
        let reply = fx
            .world
            .as_user(&fx.ada, Method::POST, "/api/v1/alert-rules", Some(settings))
            .await;
        assert_eq!(reply.status, 400, "{change}: {}", reply.text);
    }
}

// --- Delivery -----------------------------------------------------------------------------

/// What the sink heard: the recipient and the message data of each accepted mail.
struct Sink {
    port: u16,
    received: Arc<Mutex<Vec<(String, String)>>>,
}

/// An SMTP listener on 127.0.0.1 that answers `421` to the first `refuse` recipients.
async fn sink(refuse: usize) -> Sink {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = Arc::new(Mutex::new(Vec::new()));
    let refusals = Arc::new(AtomicUsize::new(refuse));
    let heard = received.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (heard, refusals) = (heard.clone(), refusals.clone());
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"220 sink ready\r\n").await.unwrap();
                let mut recipient = String::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    let verb = line.split([' ', ':']).next().unwrap_or("").to_uppercase();
                    let reply: &[u8] = match verb.as_str() {
                        "EHLO" | "HELO" => b"250 sink\r\n",
                        "MAIL" | "RSET" | "NOOP" => b"250 ok\r\n",
                        "RCPT" => {
                            let refused = refusals
                                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                                    n.checked_sub(1)
                                })
                                .is_ok();
                            if refused {
                                b"421 try again later\r\n"
                            } else {
                                recipient = line.split_once(':').unwrap().1.trim().to_owned();
                                b"250 ok\r\n"
                            }
                        }
                        "DATA" => {
                            write.write_all(b"354 go ahead\r\n").await.unwrap();
                            let mut data = String::new();
                            while let Ok(Some(line)) = lines.next_line().await {
                                if line == "." {
                                    break;
                                }
                                data.push_str(&line);
                                data.push_str("\r\n");
                            }
                            heard.lock().unwrap().push((recipient.clone(), data));
                            b"250 queued\r\n"
                        }
                        "QUIT" => {
                            write.write_all(b"221 bye\r\n").await.unwrap();
                            return;
                        }
                        _ => b"500 what\r\n",
                    };
                    write.write_all(reply).await.unwrap();
                }
            });
        }
    });
    Sink { port, received }
}

fn smtp_channel(sink: &Sink) -> Vec<Box<dyn Channel>> {
    let config = Config::parse(&format!(
        "[smtp]\nhost = \"127.0.0.1\"\nport = {}\nsecurity = \"none\"\nfrom = \"Priscus <priscus@example.com>\"",
        sink.port
    ))
    .unwrap();
    vec![Box::new(
        SmtpChannel::new(config.smtp.as_ref().unwrap()).unwrap(),
    )]
}

/// The mail body with quoted-printable line breaks and escapes undone.
fn decoded(data: &str) -> String {
    data.replace("=\r\n", "").replace("=3D", "=")
}

async fn queue_one(fx: &Fixture, at: i64) {
    fx.world
        .db
        .write(move |conn| {
            conn.execute(
                "INSERT INTO outbox (channel, recipient, subject, body_text, body_html,
                                     created_at, next_attempt_at)
                 VALUES ('email', 'ada@example.com', 'hello', 'text', '<p>html</p>', :at, :at)",
                named_params! { ":at": at },
            )
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn n3_an_alert_reaches_the_users_mailbox_over_smtp() {
    let fx = Fixture::new().await.without_starter_rules().await;
    let sink = sink(0).await;
    let host = fx.host("web-01", &fx.ada, Access::Owned).await;
    fx.report(&host, 0, &[]).await;
    fx.add_rule(&fx.ada, rule(visible(), "patch", "immediate"))
        .await;
    let reported = now();
    fx.report(&host, 1, &[CURL_MAJOR]).await;
    let at = reported + AFTER_WINDOW;
    fx.dispatch(at).await;

    let delivered = mail::drain(&fx.world.db, &smtp_channel(&sink), at)
        .await
        .unwrap();
    assert_eq!(delivered, 1);
    let received = sink.received.lock().unwrap();
    assert_eq!(received.len(), 1);
    let (recipient, data) = &received[0];
    assert_eq!(recipient, "<ada@example.com>");
    let data = decoded(data);
    assert!(
        data.contains("Subject: [Priscus] curl on web-01 is a major behind"),
        "{data}"
    );
    assert!(data.contains("multipart/alternative"), "{data}");
    assert!(
        data.contains("http://localhost:8443/packages/deb/curl"),
        "{data}"
    );
    assert!(
        data.contains("From: Priscus <priscus@example.com>"),
        "{data}"
    );
}

#[tokio::test]
async fn n3_failed_mail_is_retried_with_doubling_delays() {
    let fx = Fixture::new().await;
    let sink = sink(2).await;
    let channels = smtp_channel(&sink);
    let start = unix("2030-01-01T00:00:00Z");
    queue_one(&fx, start).await;
    let attempts = || async {
        fx.world
            .db
            .read(|conn| {
                conn.query_row(
                    "SELECT attempts, next_attempt_at, error, sent_at FROM outbox",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, Option<i64>>(3)?,
                        ))
                    },
                )
            })
            .await
            .unwrap()
    };

    assert_eq!(
        mail::drain(&fx.world.db, &channels, start).await.unwrap(),
        0
    );
    let (count, next, error, sent) = attempts().await;
    assert_eq!((count, next, sent), (1, start + 60, None));
    assert!(error.unwrap().contains("421"));

    assert_eq!(
        mail::drain(&fx.world.db, &channels, start + 59)
            .await
            .unwrap(),
        0
    );
    assert_eq!(attempts().await.0, 1, "not due yet");

    assert_eq!(
        mail::drain(&fx.world.db, &channels, start + 60)
            .await
            .unwrap(),
        0
    );
    let (count, next, ..) = attempts().await;
    assert_eq!((count, next), (2, start + 60 + 120));

    assert_eq!(
        mail::drain(&fx.world.db, &channels, start + 180)
            .await
            .unwrap(),
        1
    );
    let (count, _, error, sent) = attempts().await;
    assert_eq!((count, error, sent), (3, None, Some(start + 180)));
    assert_eq!(sink.received.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn n3_mail_is_given_up_after_a_day_and_counted_in_the_status() {
    let fx = Fixture::new().await;
    let start = now() - 2 * 86400;
    queue_one(&fx, start).await;

    // No SMTP configured: every attempt fails with a stored reason.
    mail::drain(&fx.world.db, &[], start).await.unwrap();
    mail::drain(&fx.world.db, &[], start + 25 * 3600)
        .await
        .unwrap();
    let (attempts, error): (i64, String) = fx
        .world
        .db
        .read(|conn| {
            conn.query_row("SELECT attempts, error FROM outbox", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
        })
        .await
        .unwrap();
    assert_eq!(attempts, 1, "the day-old message is no longer tried");
    assert!(error.contains("not configured"), "{error}");

    let status = fx.world.get(&fx.ada, "/api/v1/status").await.ok();
    assert_eq!(
        (
            status["outbox_queued"].as_i64(),
            status["outbox_given_up"].as_i64()
        ),
        (Some(0), Some(1))
    );
}
