use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Deserializer};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub listen: SocketAddr,
    pub public_url: String,
    pub data_dir: PathBuf,
    /// Agent binaries and `SHA256SUMS` that `/agent/{file}` hands to hosts.
    pub agents_dir: PathBuf,
    pub health_listen: Option<SocketAddr>,
    /// Reverse proxies whose `X-Forwarded-For` and `Forwarded` headers name the real client.
    /// Requests from any other address are taken at the address they come from.
    #[serde(deserialize_with = "cidrs")]
    pub trusted_proxies: Vec<Cidr>,
    pub tls: Option<Tls>,
    pub resolver: Resolver,
    pub hosts: Hosts,
    pub retention: Retention,
    pub digest: Digest,
    pub smtp: Option<Smtp>,
    pub runtime: Runtime,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub cert: PathBuf,
    pub key: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Resolver {
    #[serde(deserialize_with = "duration")]
    pub interval: Duration,
    #[serde(deserialize_with = "duration")]
    pub cache_ttl: Duration,
    pub contact: String,
    /// Fetch from loopback, private, link-local and unique-local addresses too, for an internal
    /// package mirror. By default only public addresses are fetched, because hosts choose the
    /// repository URLs the server downloads.
    pub allow_private_repos: bool,
    pub limits: BTreeMap<String, RegistryLimit>,
}

/// An IP network such as `10.0.0.0/8`; a bare address is a single-host network.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cidr {
    network: IpAddr,
    prefix_len: u8,
}

impl Cidr {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.network, ip.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix_len))
                    .unwrap_or(0);
                (u32::from(network) ^ u32::from(ip)) & mask == 0
            }
            (IpAddr::V6(network), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix_len))
                    .unwrap_or(0);
                (u128::from(network) ^ u128::from(ip)) & mask == 0
            }
            _ => false,
        }
    }
}

impl FromStr for Cidr {
    type Err = String;

    fn from_str(text: &str) -> Result<Cidr, String> {
        let invalid = || format!("invalid network {text:?}: expected an address or address/prefix");
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let network: IpAddr = address.parse().map_err(|_| invalid())?;
        let max_prefix = if network.is_ipv4() { 32 } else { 128 };
        let prefix_len = match prefix {
            Some(prefix) => prefix.parse().map_err(|_| invalid())?,
            None => max_prefix,
        };
        if prefix_len > max_prefix {
            return Err(invalid());
        }
        Ok(Cidr {
            network,
            prefix_len,
        })
    }
}

fn cidrs<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Cidr>, D::Error> {
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|text| text.parse().map_err(serde::de::Error::custom))
        .collect()
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryLimit {
    pub rps: u32,
    pub concurrency: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Hosts {
    #[serde(deserialize_with = "duration")]
    pub stale_after: Duration,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Retention {
    #[serde(deserialize_with = "duration")]
    pub changes: Duration,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Digest {
    pub hour: u8,
    pub weekday: Weekday,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
    /// Both or neither: without them the relay is used unauthenticated.
    pub username: Option<String>,
    pub password_file: Option<PathBuf>,
    pub from: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    Starttls,
    Tls,
    None,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Runtime {
    pub worker_threads: usize,
    pub log_format: LogFormat,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Text,
    Json,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: SocketAddr::from(([0, 0, 0, 0], 8443)),
            public_url: "http://localhost:8443".into(),
            data_dir: "/var/lib/priscus".into(),
            agents_dir: "/usr/local/share/priscus/agents".into(),
            health_listen: None,
            trusted_proxies: Vec::new(),
            tls: None,
            resolver: Resolver::default(),
            hosts: Hosts::default(),
            retention: Retention::default(),
            digest: Digest::default(),
            smtp: None,
            runtime: Runtime::default(),
        }
    }
}

impl Default for Resolver {
    fn default() -> Self {
        Resolver {
            interval: Duration::from_secs(30 * 60),
            cache_ttl: Duration::from_secs(12 * 3600),
            contact: String::new(),
            allow_private_repos: false,
            limits: BTreeMap::new(),
        }
    }
}

impl Default for Hosts {
    fn default() -> Self {
        Hosts {
            stale_after: Duration::from_secs(24 * 3600),
        }
    }
}

impl Default for Retention {
    fn default() -> Self {
        Retention {
            changes: Duration::from_secs(365 * 86400),
        }
    }
}

impl Default for Digest {
    fn default() -> Self {
        Digest {
            hour: 8,
            weekday: Weekday::Mon,
        }
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Runtime {
            worker_threads: 2,
            log_format: LogFormat::Text,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Config::parse(&text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn parse(text: &str) -> anyhow::Result<Config> {
        let config: Config = toml::from_str(text)?;
        if !config.public_url.starts_with("http://") && !config.public_url.starts_with("https://") {
            bail!("public_url must start with http:// or https://");
        }
        if config.digest.hour > 23 {
            bail!("digest.hour must be 0 to 23, got {}", config.digest.hour);
        }
        for (registry, limit) in &config.resolver.limits {
            if limit.rps == 0 || limit.concurrency == 0 {
                bail!("resolver.limits.{registry}: rps and concurrency must be at least 1");
            }
        }
        if let Some(smtp) = &config.smtp
            && smtp.username.is_some() != smtp.password_file.is_some()
        {
            bail!("smtp.username and smtp.password_file go together");
        }
        if config.runtime.worker_threads == 0 {
            bail!("runtime.worker_threads must be at least 1");
        }
        Ok(config)
    }

    pub fn is_https(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    /// `scheme://host[:port]` of `public_url`, as browsers send it in `Origin`.
    pub fn origin(&self) -> &str {
        let after_scheme = self.public_url.find("://").map_or(0, |i| i + 3);
        match self.public_url[after_scheme..].find('/') {
            Some(i) => &self.public_url[..after_scheme + i],
            None => &self.public_url,
        }
    }

    /// The `__Host-` prefix makes browsers insist on Secure and Path=/, so it only works over https.
    pub fn cookie_name(&self) -> &'static str {
        if self.is_https() {
            "__Host-priscus"
        } else {
            "priscus"
        }
    }
}

fn duration<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let text = String::deserialize(deserializer)?;
    parse_duration(&text).map_err(serde::de::Error::custom)
}

/// Parses `<number><unit>` with unit `s`, `m`, `h` or `d`, e.g. `30m`.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let split = text.len().saturating_sub(1);
    let (number, unit) = text.split_at_checked(split).unwrap_or((text, ""));
    let seconds_per_unit = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => {
            return Err(format!(
                "invalid duration {text:?}: expected a number and s, m, h or d"
            ));
        }
    };
    let count: u64 = number
        .parse()
        .map_err(|_| format!("invalid duration {text:?}: {number:?} is not a whole number"))?;
    Ok(Duration::from_secs(count * seconds_per_unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_durations() {
        let cases = [
            ("45s", Some(45)),
            ("30m", Some(1800)),
            ("12h", Some(43200)),
            ("365d", Some(31_536_000)),
            ("", None),
            ("m", None),
            ("10", None),
            ("1.5h", None),
            ("5w", None),
        ];
        for (text, want) in cases {
            assert_eq!(
                parse_duration(text).ok().map(|d| d.as_secs()),
                want,
                "{text:?}"
            );
        }
    }

    #[test]
    fn empty_config_uses_defaults() {
        let config = Config::parse("").unwrap();
        assert_eq!(config.listen.port(), 8443);
        assert_eq!(config.resolver.interval, Duration::from_secs(1800));
        assert_eq!(config.origin(), "http://localhost:8443");
    }

    #[test]
    fn trusted_proxies_are_addresses_or_networks() {
        let config =
            Config::parse("trusted_proxies = [\"127.0.0.1\", \"10.0.0.0/8\", \"fd00::/8\"]")
                .unwrap();
        let trusted = |ip: &str| {
            config
                .trusted_proxies
                .iter()
                .any(|c| c.contains(ip.parse().unwrap()))
        };
        for (ip, want) in [
            ("127.0.0.1", true),
            ("127.0.0.2", false),
            ("10.200.3.4", true),
            ("11.0.0.1", false),
            ("fd12::1", true),
            ("fe80::1", false),
            ("::ffff:10.1.1.1", true),
        ] {
            assert_eq!(trusted(ip), want, "{ip}");
        }
        for text in [
            "trusted_proxies = [\"10.0.0.0/33\"]",
            "trusted_proxies = [\"proxy\"]",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn rejects_unknown_keys() {
        for text in [
            "lisen = \"0.0.0.0:1\"",
            "[hosts]\nstale = \"1h\"",
            "[smtp]\nhost = \"h\"\nport = 25\nsecurity = \"none\"\nusername = \"u\"\npassword_file = \"p\"\nfrom = \"f\"\npassword = \"x\"",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn origin_drops_the_path() {
        let config = Config::parse("public_url = \"https://priscus.internal:8443/app/\"").unwrap();
        assert_eq!(config.origin(), "https://priscus.internal:8443");
        assert_eq!(config.cookie_name(), "__Host-priscus");
    }
}
