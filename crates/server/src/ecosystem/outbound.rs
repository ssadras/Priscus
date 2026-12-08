//! Which addresses the server may fetch from. Hosts choose the repository URLs in their reports
//! and the server downloads them, so by default a URL must not lead to the server's own machine
//! or network (SSRF). The check runs on the addresses the connection really uses, which also
//! covers redirects, and on IP addresses written into a URL, which are never resolved.
//!
//! A proxy named in the standard `*_PROXY` variables resolves names itself and is trusted
//! as the operator's own choice.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;

const MAX_REDIRECTS: usize = 5;

/// Whether the address is neither this machine nor on a private network. Anything a mirror
/// would normally be reached at over the internet is public.
pub(super) fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && (64..128).contains(&b);
    let reserved = a >= 240 || a == 0;
    let protocol_assignments = [a, b, c] == [192, 0, 0];
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || shared
        || reserved
        || protocol_assignments)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    // 64:ff9b::/96 maps IPv4 addresses into IPv6 for NAT64 gateways.
    let [first, second, ..] = ip.segments();
    if first == 0x64 && second == 0xff9b {
        let [.., a, b, c, d] = ip.octets();
        return is_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local())
}

/// The IP address written in `url`, if its host is one.
fn literal_address(url: &Url) -> Option<IpAddr> {
    url.host_str()?
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .ok()
}

/// Refuses a URL whose host is a non-public IP address. Names are checked when they resolve.
pub(super) fn check_literal(url: &Url) -> Result<(), String> {
    match literal_address(url) {
        Some(ip) if !is_public(ip) => Err(format!(
            "{ip} is not a public address (see resolver.allow_private_repos)"
        )),
        _ => Ok(()),
    }
}

pub(super) fn redirect_policy(allow_private: bool) -> Policy {
    Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(format!("more than {MAX_REDIRECTS} redirects"));
        }
        match check_literal(attempt.url()) {
            Err(refusal) if !allow_private => attempt.error(refusal),
            _ => attempt.follow(),
        }
    })
}

/// Resolves names with the system resolver and keeps the public addresses only.
pub(super) struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let all: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let public: Vec<SocketAddr> = all
                .iter()
                .copied()
                .filter(|addr| is_public(addr.ip()))
                .collect();
            if public.is_empty() {
                let found: Vec<String> = all.iter().map(|addr| addr.ip().to_string()).collect();
                return Err(format!(
                    "{host} resolves to {}, which is not a public address (see resolver.allow_private_repos)",
                    found.join(", ")
                )
                .into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::Router;
    use axum::response::Redirect;
    use axum::routing::get;

    use super::*;
    use crate::config::Config;
    use crate::ecosystem::upstream::{Answer, Http};

    const TIMEOUT: Duration = Duration::from_secs(10);

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(axum::serve(listener, router).into_future());
        base
    }

    fn http(allow_private_repos: bool) -> Http {
        let config = Config::parse(&format!(
            "[resolver]\nallow_private_repos = {allow_private_repos}"
        ))
        .unwrap();
        Http::new(&config.resolver).unwrap()
    }

    #[tokio::test]
    async fn loopback_is_refused_unless_private_repos_are_allowed() {
        let base = serve(Router::new().route("/ok", get(|| async { "ok" }))).await;
        let by_name = base.replace("127.0.0.1", "localhost");
        for url in [format!("{base}/ok"), format!("{by_name}/ok")] {
            let error = http(false)
                .get(&url, None, TIMEOUT)
                .await
                .err()
                .expect("refused");
            assert!(error.message.contains("not a public address"), "{error:?}");
            let answer = http(true).get(&url, None, TIMEOUT).await;
            assert!(matches!(answer, Ok(Answer::Body(_))), "{url}");
        }
    }

    #[tokio::test]
    async fn a_redirect_loop_stops_after_five_hops() {
        let base =
            serve(Router::new().route("/again", get(|| async { Redirect::to("/again") }))).await;
        let error = http(true)
            .get(&format!("{base}/again"), None, TIMEOUT)
            .await
            .err()
            .expect("the loop fails");
        assert!(error.message.contains("redirects"), "{error:?}");
    }

    #[tokio::test]
    async fn a_redirect_to_a_private_address_is_refused() {
        let base = serve(Router::new().route(
            "/away",
            get(|| async { Redirect::temporary("http://169.254.169.254/latest/meta-data") }),
        ))
        .await;
        // The first hop is the local server, so this builds the client by hand to reach it.
        let client = reqwest::Client::builder()
            .redirect(redirect_policy(false))
            .build()
            .unwrap();
        let error = client.get(format!("{base}/away")).send().await.unwrap_err();
        assert!(error.is_redirect(), "{error}");
        assert!(
            crate::ecosystem::upstream::error_chain(&error).contains("not a public address"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_fetch_names_its_cause() {
        let error = http(true)
            .get("http://127.0.0.1:1/", None, TIMEOUT)
            .await
            .err()
            .expect("nothing listens on port 1");
        assert!(
            error.message.to_lowercase().contains("refused"),
            "the error chain must reach the connection error: {error:?}"
        );
    }

    #[test]
    fn only_public_addresses_are_allowed() {
        let cases = [
            ("1.1.1.1", true),
            ("93.184.216.34", true),
            ("2606:4700:4700::1111", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("172.16.0.1", false),
            ("172.32.0.1", true),
            ("192.168.1.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("::1", false),
            ("::", false),
            ("fc00::1", false),
            ("fd12:3456::1", false),
            ("fe80::1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:8.8.8.8", true),
            ("64:ff9b::7f00:1", false),
            ("64:ff9b::808:808", true),
        ];
        for (ip, want) in cases {
            assert_eq!(is_public(ip.parse().unwrap()), want, "{ip}");
        }
    }

    #[test]
    fn urls_with_an_address_for_a_host_are_checked_at_once() {
        let cases = [
            ("http://127.0.0.1:8080/x", false),
            ("http://[::1]/x", false),
            ("http://2130706433/x", false),
            ("http://169.254.169.254/latest", false),
            ("http://8.8.8.8/x", true),
            ("https://deb.debian.org/debian", true),
        ];
        for (url, want) in cases {
            let parsed = Url::parse(url).unwrap();
            assert_eq!(check_literal(&parsed).is_ok(), want, "{url}");
        }
    }
}
