//! The address a request really comes from, for the login throttle.

use std::net::IpAddr;

use axum::http::HeaderMap;

use crate::config::Cidr;

/// `peer` is the address of the TCP connection. Only when it is a trusted proxy are the
/// `Forwarded` or `X-Forwarded-For` headers read, from the right: each proxy appends the address
/// it saw, so the rightmost one that is not itself a trusted proxy is the nearest address no
/// trusted proxy vouches for. Anything further left is written by the client and ignored.
pub fn resolve(peer: IpAddr, headers: &HeaderMap, trusted_proxies: &[Cidr]) -> IpAddr {
    let is_trusted = |ip: &IpAddr| trusted_proxies.iter().any(|network| network.contains(*ip));
    let peer = peer.to_canonical();
    if !is_trusted(&peer) {
        return peer;
    }
    let mut chain = forwarded_for(headers);
    if chain.is_empty() {
        chain = x_forwarded_for(headers);
    }
    chain
        .iter()
        .rev()
        .find(|ip| !is_trusted(ip))
        .or(chain.first())
        .copied()
        .unwrap_or(peer)
}

/// The `for=` addresses of every `Forwarded` element (RFC 7239), leftmost first. Elements
/// naming an obfuscated identifier or `unknown` are left out.
fn forwarded_for(headers: &HeaderMap) -> Vec<IpAddr> {
    headers
        .get_all("forwarded")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|element| {
            element.split(';').find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                name.trim()
                    .eq_ignore_ascii_case("for")
                    .then(|| parse_node(value.trim().trim_matches('"')))
                    .flatten()
            })
        })
        .collect()
}

fn x_forwarded_for(headers: &HeaderMap) -> Vec<IpAddr> {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|address| address.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .collect()
}

/// `192.0.2.1`, `192.0.2.1:4711`, `[2001:db8::1]` or `[2001:db8::1]:4711`.
fn parse_node(node: &str) -> Option<IpAddr> {
    let address = match node.strip_prefix('[') {
        Some(rest) => rest.split_once(']')?.0,
        None => node.split_once(':').map_or(node, |(host, _port)| host),
    };
    address.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    fn resolve_with(peer: &str, pairs: &[(&'static str, &'static str)]) -> String {
        let trusted = ["10.0.0.0/8".parse().unwrap(), "::1".parse().unwrap()];
        resolve(peer.parse().unwrap(), &headers(pairs), &trusted).to_string()
    }

    #[test]
    fn headers_from_an_untrusted_peer_are_ignored() {
        let got = resolve_with("203.0.113.9", &[("x-forwarded-for", "198.51.100.1")]);
        assert_eq!(got, "203.0.113.9");
    }

    #[test]
    fn the_rightmost_untrusted_address_is_the_client() {
        let cases = [
            // The client wrote the first entry; the proxy appended the second.
            ("10.0.0.1", "6.6.6.6, 198.51.100.1", "198.51.100.1"),
            ("10.0.0.1", "198.51.100.1, 10.0.0.7", "198.51.100.1"),
            ("10.0.0.1", "10.0.0.7, 10.0.0.8", "10.0.0.7"),
            ("10.0.0.1", "garbage", "10.0.0.1"),
            ("::1", "2001:db8::5", "2001:db8::5"),
        ];
        for (peer, chain, want) in cases {
            assert_eq!(
                resolve_with(peer, &[("x-forwarded-for", chain)]),
                want,
                "{chain}"
            );
        }
    }

    #[test]
    fn every_forwarded_header_line_counts() {
        let got = resolve_with(
            "10.0.0.1",
            &[
                ("x-forwarded-for", "6.6.6.6"),
                ("x-forwarded-for", "198.51.100.1"),
            ],
        );
        assert_eq!(got, "198.51.100.1");
    }

    #[test]
    fn the_forwarded_header_is_read_like_x_forwarded_for() {
        let got = resolve_with(
            "10.0.0.1",
            &[(
                "forwarded",
                "for=6.6.6.6, for=\"[2001:db8::1]:4711\";proto=https;by=10.0.0.1",
            )],
        );
        assert_eq!(got, "2001:db8::1");
        assert_eq!(
            resolve_with("10.0.0.1", &[("forwarded", "for=198.51.100.1:80")]),
            "198.51.100.1"
        );
    }
}
