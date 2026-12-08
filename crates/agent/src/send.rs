use std::fs;
use std::io::Write;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::write::GzEncoder;
use ureq::tls::{PemItem, RootCerts, TlsConfig, parse_pem};

/// Pauses before the second, third and fourth attempt (architecture §5.8).
pub const BACKOFF: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(120),
    Duration::from_secs(480),
];

// A misbehaving server must not keep a timer-started run alive for hours.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(900);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

enum Failure {
    Retry {
        reason: String,
        retry_after: Option<Duration>,
    },
    Final(String),
}

pub fn send_report(
    server: &str,
    token: &str,
    ca_file: Option<&Path>,
    json: &[u8],
    backoff: &[Duration],
) -> Result<()> {
    let body = gzip(json)?;
    let agent = build_agent(ca_file)?;
    let url = format!("{}/api/v1/reports", server.trim_end_matches('/'));
    for attempt in 0.. {
        let (reason, retry_after) = match post(&agent, &url, token, &body) {
            Ok(()) => return Ok(()),
            Err(Failure::Final(reason)) => bail!("{url}: {reason}"),
            Err(Failure::Retry {
                reason,
                retry_after,
            }) => (reason, retry_after),
        };
        let Some(pause) = backoff.get(attempt) else {
            bail!("{url}: {reason}, giving up after {} attempts", attempt + 1);
        };
        let pause =
            retry_after.map_or_else(|| with_jitter(*pause), |wanted| wanted.min(MAX_RETRY_AFTER));
        log!(
            "warn",
            "sending the report failed, will retry",
            reason = reason,
            wait_secs = pause.as_secs()
        );
        sleep(pause);
    }
    unreachable!("the loop only ends by returning")
}

fn gzip(json: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(json)?;
    Ok(encoder.finish()?)
}

fn build_agent(ca_file: Option<&Path>) -> Result<ureq::Agent> {
    let mut tls = TlsConfig::builder();
    if let Some(path) = ca_file {
        let pem = fs::read(path).with_context(|| format!("reading ca_file {}", path.display()))?;
        let mut certs = Vec::new();
        for item in parse_pem(&pem) {
            if let PemItem::Certificate(cert) =
                item.with_context(|| format!("parsing ca_file {}", path.display()))?
            {
                certs.push(cert);
            }
        }
        if certs.is_empty() {
            bail!("ca_file {} holds no certificate", path.display());
        }
        tls = tls.root_certs(RootCerts::new_with_certs(&certs));
    }
    let config = ureq::Agent::config_builder()
        .tls_config(tls.build())
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build();
    Ok(config.into())
}

fn post(agent: &ureq::Agent, url: &str, token: &str, body: &[u8]) -> Result<(), Failure> {
    let response = agent
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .header("Content-Encoding", "gzip")
        .send(body)
        .map_err(|error| Failure::Retry {
            reason: error.to_string(),
            retry_after: None,
        })?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(());
    }
    let reason = format!("server answered {status}");
    if status >= 500 || status == 408 || status == 429 {
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse().ok())
            .map(Duration::from_secs);
        return Err(Failure::Retry {
            reason,
            retry_after,
        });
    }
    Err(Failure::Final(reason))
}

// Up to a quarter on top, so hosts that started together do not retry together.
fn with_jitter(pause: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    pause + pause.mul_f64(f64::from(nanos % 1000) / 4000.0)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use flate2::read::GzDecoder;

    use super::*;

    const FAST: [Duration; 3] = [Duration::from_millis(5); 3];

    // Serves one canned response per connection and returns the request bodies it saw.
    fn serve(responses: Vec<&'static str>) -> (String, thread::JoinHandle<Vec<Vec<u8>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut bodies = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                bodies.push(read_request(&mut stream));
                stream.write_all(response.as_bytes()).unwrap();
            }
            bodies
        });
        (url, handle)
    }

    fn read_request(stream: &mut impl Read) -> Vec<u8> {
        let mut data = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = stream.read(&mut chunk).unwrap();
            data.extend_from_slice(&chunk[..read]);
            let Some(split) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&data[..split]).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            if data.len() >= split + 4 + length {
                return data[split + 4..].to_vec();
            }
        }
    }

    const UNAVAILABLE: &str =
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const BAD_REQUEST: &str =
        "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    #[test]
    fn a3_retries_503_until_the_server_accepts_the_report() {
        let (url, server) = serve(vec![UNAVAILABLE, UNAVAILABLE, OK]);
        send_report(&url, "prs_h_x", None, b"{\"format\":1}", &FAST).unwrap();
        let bodies = server.join().unwrap();
        assert_eq!(bodies.len(), 3);
        let mut json = String::new();
        GzDecoder::new(&bodies[2][..])
            .read_to_string(&mut json)
            .unwrap();
        assert_eq!(json, "{\"format\":1}");
    }

    #[test]
    fn a3_client_errors_are_not_retried() {
        let (url, server) = serve(vec![BAD_REQUEST]);
        let error = send_report(&url, "prs_h_x", None, b"{}", &FAST).unwrap_err();
        assert!(error.to_string().contains("400"), "{error}");
        assert_eq!(server.join().unwrap().len(), 1);
    }

    #[test]
    fn a3_gives_up_after_four_attempts() {
        let (url, server) = serve(vec![UNAVAILABLE; 4]);
        let error = send_report(&url, "prs_h_x", None, b"{}", &FAST).unwrap_err();
        assert!(error.to_string().contains("4 attempts"), "{error}");
        assert_eq!(server.join().unwrap().len(), 4);
    }

    #[test]
    fn retry_after_replaces_the_backoff() {
        let slow = [Duration::from_secs(3600); 3];
        let (url, server) = serve(vec![
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            OK,
        ]);
        send_report(&url, "prs_h_x", None, b"{}", &slow).unwrap();
        assert_eq!(server.join().unwrap().len(), 2);
    }
}
