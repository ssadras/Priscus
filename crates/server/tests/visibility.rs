//! Implementation plan 6.4: no route shows a user anything about a host they cannot see.

mod common;

use axum::http::{Method, StatusCode};
use common::{Account, Auth, Host, World, deb_source, report_body};
use priscus_server::api::routes;
use priscus_server::auth::Access;
use serde_json::{Value, json};

/// Name, owner indexes into `[A, B, C]`, access, and a package only this host reports.
const HOSTS: [(&str, &[usize], Access, &str); 4] = [
    ("host-aonly", &[0], Access::Owned, "zz-aonly-pkg"),
    ("host-shared", &[0, 1], Access::Owned, "zz-shared-pkg"),
    ("host-public", &[2], Access::Public, "zz-public-pkg"),
    ("host-conly", &[2], Access::Owned, "zz-conly-pkg"),
];
const COMMON_PACKAGE: &str = "zz-common-pkg";

fn owns(user: usize, host: usize) -> bool {
    HOSTS[host].1.contains(&user)
}

fn sees(user: usize, host: usize) -> bool {
    owns(user, host) || HOSTS[host].2 == Access::Public
}

#[derive(Clone, Copy)]
enum Who {
    Session(usize),
    ApiToken(usize),
    HostToken(usize),
    Nobody,
}

impl Who {
    /// Whether this caller may learn that `host` exists.
    fn sees(self, host: usize) -> bool {
        match self {
            Who::Session(user) | Who::ApiToken(user) => sees(user, host),
            Who::HostToken(own) => own == host,
            Who::Nobody => false,
        }
    }
}

struct Probe {
    who: Who,
    method: Method,
    path: String,
    body: Option<Value>,
    expected: StatusCode,
    /// Runs after everything else, because it removes hosts.
    destructive: bool,
}

fn probe(
    who: Who,
    method: &Method,
    path: &str,
    body: Option<Value>,
    expected: StatusCode,
) -> Probe {
    Probe {
        who,
        method: method.clone(),
        path: path.to_owned(),
        body,
        expected,
        destructive: false,
    }
}

struct Setup {
    world: World,
    users: Vec<Account>,
    hosts: Vec<Host>,
}

async fn setup() -> Setup {
    let world = World::new().await;
    let mut users = Vec::new();
    for name in ["alice", "bob", "carol"] {
        users.push(world.user(name).await);
    }
    let mut hosts = Vec::new();
    for (name, owners, access, package) in HOSTS {
        let owners: Vec<&Account> = owners.iter().map(|&i| &users[i]).collect();
        let host = world.host(name, &owners, access).await;
        let source = deb_source(&[(package, "1.0", "2.0"), (COMMON_PACKAGE, "1.0", "1.1")]);
        world.report(&host, vec![source]).await;
        hosts.push(host);
    }
    Setup {
        world,
        users,
        hosts,
    }
}

/// Every probe the table holds for one route, or `None` if the route is not in the table.
fn probes(method: &Method, path: &str, hosts: &[Host], users: &[Account]) -> Option<Vec<Probe>> {
    let everyone = |expected: StatusCode| -> Vec<Probe> {
        (0..users.len())
            .map(|user| probe(Who::Session(user), method, path, None, expected))
            .collect()
    };
    // One probe per user and host, answered 404 when hidden and 403 when only visible.
    let per_host =
        |template: &str, body: &dyn Fn(usize) -> Option<Value>, owner_status: StatusCode| {
            let mutates = *method != Method::GET;
            let mut probes = Vec::new();
            for user in 0..users.len() {
                for (index, host) in hosts.iter().enumerate() {
                    let expected = match (sees(user, index), owns(user, index) || !mutates) {
                        (false, _) => StatusCode::NOT_FOUND,
                        (true, false) => StatusCode::FORBIDDEN,
                        (true, true) => owner_status,
                    };
                    let path = template.replace("{id}", &host.id.to_string());
                    let destructive = *method == Method::DELETE && expected == owner_status;
                    probes.push(Probe {
                        destructive,
                        ..probe(Who::Session(user), method, &path, body(index), expected)
                    });
                }
            }
            // Deleting works once per host: keep the first owner's attempt only.
            let mut deleted = Vec::new();
            probes.retain(|p| {
                if !p.destructive {
                    return true;
                }
                let fresh = !deleted.contains(&p.path);
                deleted.push(p.path.clone());
                fresh
            });
            probes
        };
    let owner_ids = |host: usize| {
        HOSTS[host]
            .1
            .iter()
            .map(|&i| users[i].id)
            .collect::<Vec<_>>()
    };

    Some(match (method.as_str(), path) {
        ("POST", "/api/v1/auth/login") => vec![probe(
            Who::Nobody,
            method,
            path,
            Some(json!({ "email": "alice@example.com", "password": "wrong password" })),
            StatusCode::UNAUTHORIZED,
        )],
        ("POST", "/api/v1/auth/logout") => vec![probe(
            Who::Nobody,
            method,
            path,
            Some(json!({})),
            StatusCode::NO_CONTENT,
        )],
        (
            "GET",
            "/api/v1/me"
            | "/api/v1/ecosystems"
            | "/api/v1/environments"
            | "/api/v1/overview"
            | "/api/v1/hosts"
            | "/api/v1/packages"
            | "/api/v1/status"
            | "/api/v1/users",
        ) => {
            let mut probes = everyone(StatusCode::OK);
            for user in 0..users.len() {
                probes.push(probe(
                    Who::ApiToken(user),
                    method,
                    path,
                    None,
                    StatusCode::OK,
                ));
            }
            probes
        }
        ("POST", "/api/v1/reports") => (0..hosts.len())
            .map(|host| {
                let body = report_body(
                    HOSTS[host].0,
                    "2026-12-07T10:00:00Z",
                    vec![deb_source(&[(HOSTS[host].3, "1.5", "2.0")])],
                );
                probe(
                    Who::HostToken(host),
                    method,
                    path,
                    Some(body),
                    StatusCode::OK,
                )
            })
            .collect(),
        ("POST", "/api/v1/hosts") => {
            let mut probes = Vec::new();
            for user in 0..users.len() {
                let body = json!({ "name": format!("enrolled-{user}"), "access": "owned" });
                probes.push(probe(
                    Who::Session(user),
                    method,
                    path,
                    Some(body.clone()),
                    StatusCode::OK,
                ));
                probes.push(probe(
                    Who::ApiToken(user),
                    method,
                    path,
                    Some(body),
                    StatusCode::FORBIDDEN,
                ));
            }
            probes
        }
        ("GET", "/api/v1/hosts/{id}") => per_host("/api/v1/hosts/{id}", &|_| None, StatusCode::OK),
        ("GET", "/api/v1/hosts/{id}/packages") => {
            per_host("/api/v1/hosts/{id}/packages", &|_| None, StatusCode::OK)
        }
        ("PATCH", "/api/v1/hosts/{id}") => per_host(
            "/api/v1/hosts/{id}",
            &|host| Some(json!({ "access": HOSTS[host].2 })),
            StatusCode::OK,
        ),
        ("DELETE", "/api/v1/hosts/{id}") => {
            per_host("/api/v1/hosts/{id}", &|_| None, StatusCode::NO_CONTENT)
        }
        ("PUT", "/api/v1/hosts/{id}/owners") => {
            let mut probes = per_host(
                "/api/v1/hosts/{id}/owners",
                &|host| Some(json!({ "owners": owner_ids(host) })),
                StatusCode::NO_CONTENT,
            );
            // Personal API tokens may not change owners, even for hosts they own.
            for user in 0..users.len() {
                for (index, host) in hosts.iter().enumerate() {
                    probes.push(probe(
                        Who::ApiToken(user),
                        method,
                        &format!("/api/v1/hosts/{}/owners", host.id),
                        Some(json!({ "owners": owner_ids(index) })),
                        StatusCode::FORBIDDEN,
                    ));
                }
            }
            probes
        }
        ("GET", "/api/v1/packages/{ecosystem}/{*name}") => {
            let mut probes = Vec::new();
            for user in 0..users.len() {
                for (index, (.., package)) in HOSTS.iter().enumerate() {
                    let expected = if sees(user, index) {
                        StatusCode::OK
                    } else {
                        StatusCode::NOT_FOUND
                    };
                    probes.push(probe(
                        Who::Session(user),
                        method,
                        &format!("/api/v1/packages/deb/{package}"),
                        None,
                        expected,
                    ));
                }
                let common = format!("/api/v1/packages/deb/{COMMON_PACKAGE}");
                probes.push(probe(
                    Who::Session(user),
                    method,
                    &common,
                    None,
                    StatusCode::OK,
                ));
            }
            probes
        }
        _ => return None,
    })
}

/// Everything about a host an outsider must never see.
fn markers(host: usize) -> [&'static str; 2] {
    [HOSTS[host].0, HOSTS[host].3]
}

#[tokio::test]
async fn no_route_shows_a_host_to_a_user_who_cannot_see_it() {
    let Setup {
        world,
        users,
        hosts,
    } = setup().await;

    let mut table = Vec::new();
    for (method, path) in routes() {
        let found = probes(&method, path, &hosts, &users)
            .unwrap_or_else(|| panic!("{method} {path} is missing from the visibility table"));
        table.extend(found);
    }
    table.sort_by_key(|probe| probe.destructive);

    for probe in &table {
        let (auth, who_label) = match probe.who {
            Who::Session(user) => (Some(Auth::Session(&users[user])), users[user].name.clone()),
            Who::ApiToken(user) => (
                Some(Auth::ApiToken(&users[user])),
                format!("{} (token)", users[user].name),
            ),
            Who::HostToken(host) => (
                Some(Auth::Bearer(&hosts[host].token)),
                hosts[host].name.clone(),
            ),
            Who::Nobody => (None, "nobody".into()),
        };
        let reply = world
            .send(auth, probe.method.clone(), &probe.path, probe.body.clone())
            .await;
        let what = format!("{who_label}: {} {}", probe.method, probe.path);
        assert_eq!(reply.status, probe.expected, "{what}: {}", reply.text);
        for host in (0..hosts.len()).filter(|&host| !probe.who.sees(host)) {
            for marker in markers(host) {
                assert!(
                    !reply.text.contains(marker),
                    "{what} leaks {marker}: {}",
                    reply.text
                );
            }
        }
    }
}

#[tokio::test]
async fn rollups_count_only_visible_hosts() {
    let Setup { world, users, .. } = setup().await;
    for (user, account) in users.iter().enumerate() {
        let visible = (0..HOSTS.len()).filter(|&host| sees(user, host)).count();

        let overview = world.get(account, "/api/v1/overview").await.ok();
        assert_eq!(overview["host_count"], visible, "{} overview", account.name);
        assert_eq!(
            overview["totals"]["major"], visible,
            "{} totals",
            account.name
        );

        let hosts = world.get(account, "/api/v1/hosts").await.ok();
        assert_eq!(
            hosts.as_array().unwrap().len(),
            visible,
            "{} hosts",
            account.name
        );

        let packages = world.get(account, "/api/v1/packages?q=zz-").await.ok();
        let common = packages["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|package| package["name"] == COMMON_PACKAGE)
            .unwrap();
        assert_eq!(common["hosts"], visible, "{} package hosts", account.name);
        assert_eq!(packages["packages"].as_array().unwrap().len(), visible + 1);
    }
}
