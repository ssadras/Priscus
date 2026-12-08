//! The Docker-compatible API (Docker and Podman) over a Unix socket.
//! HTTP/1.0 with `Connection: close` keeps this to a request and a read to the end: no chunked
//! bodies, no keep-alive, no HTTP library.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: u64 = 32 << 20;

pub struct RunningContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    /// The container's main process, as seen from the host's PID namespace.
    pub pid: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Listed {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Inspected {
    id: String,
    name: String,
    config: InspectedConfig,
    state: InspectedState,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedConfig {
    image: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedState {
    pid: u32,
}

/// `docker` or `podman`, judged by the socket path: both speak the same API on any path.
pub fn runtime_name(socket: &Path) -> &'static str {
    if socket.to_string_lossy().contains("podman") {
        "podman"
    } else {
        "docker"
    }
}

/// Running containers with a live main process. One that stops between the listing and its
/// inspection is skipped.
pub fn list_running(socket: &Path) -> Result<Vec<RunningContainer>> {
    let listed: Vec<Listed> = serde_json::from_slice(&get(socket, "/containers/json")?)
        .with_context(|| format!("parsing the container list of {}", socket.display()))?;
    let mut containers = Vec::new();
    for Listed { id } in listed {
        let inspected = get(socket, &format!("/containers/{id}/json"))
            .and_then(|body| Ok(serde_json::from_slice::<Inspected>(&body)?));
        match inspected {
            Ok(inspected) if inspected.state.pid != 0 => containers.push(inspected.into()),
            Ok(_) => {}
            Err(error) => log!(
                "warn",
                "skipping container",
                id = id,
                error = format!("{error:#}")
            ),
        }
    }
    Ok(containers)
}

impl From<Inspected> for RunningContainer {
    fn from(inspected: Inspected) -> Self {
        RunningContainer {
            id: inspected.id,
            // Docker prefixes the name with a slash, Podman does not.
            name: inspected.name.trim_start_matches('/').to_owned(),
            image: inspected.config.image,
            pid: inspected.state.pid,
        }
    }
}

fn get(socket: &Path, path: &str) -> Result<Vec<u8>> {
    let mut stream = UnixStream::connect(socket)
        .with_context(|| format!("connecting to {}", socket.display()))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .with_context(|| format!("sending GET {path} to {}", socket.display()))?;
    let mut response = Vec::new();
    // One byte over the limit tells a truncated read from a response that fits exactly.
    stream
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut response)
        .with_context(|| format!("reading {path} from {}", socket.display()))?;
    if response.len() as u64 > MAX_RESPONSE_BYTES {
        bail!(
            "{path} from {} is over {MAX_RESPONSE_BYTES} bytes",
            socket.display()
        );
    }
    parse_response(&response).with_context(|| format!("GET {path} on {}", socket.display()))
}

fn parse_response(response: &[u8]) -> Result<Vec<u8>> {
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .context("response has no end of headers")?;
    let head = String::from_utf8_lossy(&response[..split]);
    let body = &response[split + 4..];
    let mut lines = head.lines();
    let status = lines.next().unwrap_or_default();
    if status.split(' ').nth(1) != Some("200") {
        let detail = String::from_utf8_lossy(&body[..body.len().min(200)]);
        bail!("status {status:?}: {}", detail.trim());
    }
    if lines.any(|line| line.to_ascii_lowercase().replace(' ', "") == "transfer-encoding:chunked") {
        bail!("chunked responses are not supported");
    }
    Ok(body.to_vec())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::thread::{self, JoinHandle};

    use super::*;

    // Captured from a live Docker daemon.
    const LIST: &str = include_str!("../../../../testdata/containers/docker-list.json");
    const INSPECT_PYAPP: &str =
        include_str!("../../../../testdata/containers/docker-inspect-pyapp.json");
    const INSPECT_NODEAPP: &str =
        include_str!("../../../../testdata/containers/docker-inspect-nodeapp.json");
    const INSPECT_DISTROLESS: &str =
        include_str!("../../../../testdata/containers/docker-inspect-distroless.json");
    // Written by hand in the shape of Podman's compat API: no live Podman was available.
    const INSPECT_PODMAN: &str =
        include_str!("../../../../testdata/containers/podman-inspect-blog.json");

    const DISTROLESS_ID: &str = "ee94db743cdab66c88c9e11194d953168951540e5d6a66fef55a5d0d476a5405";
    const NODEAPP_ID: &str = "0d887166f725a4d9dcca6c107caab73fcf1ca78d0d57c5a3341336f8bad7425f";
    const PYAPP_ID: &str = "eced5fcbeda21396822b3ea4d2c727b379bfcf88727557125b11e359efd720aa";

    struct FakeRuntime {
        socket: PathBuf,
        server: Option<JoinHandle<Vec<String>>>,
    }

    impl FakeRuntime {
        /// Answers one request per route, in order, and records the request lines it saw.
        fn start(name: &str, routes: Vec<(String, &'static str, String)>) -> FakeRuntime {
            let socket =
                std::env::temp_dir().join(format!("prs-{name}-{}.sock", std::process::id()));
            fs::remove_file(&socket).ok();
            let listener = UnixListener::bind(&socket).unwrap();
            let server = thread::spawn(move || {
                let mut seen = Vec::new();
                for (path, status, body) in routes {
                    let (stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut request_line = String::new();
                    reader.read_line(&mut request_line).unwrap();
                    seen.push(request_line.trim_end().to_owned());
                    assert!(request_line.contains(&path), "{request_line} vs {path}");
                    let mut stream = reader.into_inner();
                    write!(
                        stream,
                        "HTTP/1.0 {status}\r\nContent-Type: application/json\r\n\r\n{body}"
                    )
                    .unwrap();
                }
                seen
            });
            FakeRuntime {
                socket,
                server: Some(server),
            }
        }

        fn finish(mut self) -> Vec<String> {
            self.server.take().unwrap().join().unwrap()
        }
    }

    impl Drop for FakeRuntime {
        fn drop(&mut self) {
            // Best effort: a leftover socket file must not fail the test run.
            fs::remove_file(&self.socket).ok();
        }
    }

    fn ok(path: &str, body: &str) -> (String, &'static str, String) {
        (path.to_owned(), "200 OK", body.to_owned())
    }

    #[test]
    fn lists_running_containers_through_list_and_inspect() {
        let fake = FakeRuntime::start(
            "list",
            vec![
                ok("/containers/json", LIST),
                ok(
                    &format!("/containers/{DISTROLESS_ID}/json"),
                    INSPECT_DISTROLESS,
                ),
                ok(&format!("/containers/{NODEAPP_ID}/json"), INSPECT_NODEAPP),
                ok(&format!("/containers/{PYAPP_ID}/json"), INSPECT_PYAPP),
            ],
        );
        let containers = list_running(&fake.socket).unwrap();
        let summary: Vec<_> = containers
            .iter()
            .map(|c| (c.name.as_str(), c.image.as_str(), c.pid))
            .collect();
        assert_eq!(
            summary,
            [
                ("distroless", "gcr.io/distroless/python3-debian12", 6254),
                ("nodeapp", "node:22-alpine", 3819),
                ("pyapp", "python:3.12-slim", 32748),
            ]
        );
        assert_eq!(containers[0].id, DISTROLESS_ID);
        let seen = fake.finish();
        assert_eq!(seen[0], "GET /containers/json HTTP/1.0");
    }

    #[test]
    fn podman_names_have_no_leading_slash() {
        let fake = FakeRuntime::start(
            "podman",
            vec![
                ok(
                    "/containers/json",
                    r#"[{"Id":"9a8b7c6d5e4f30211203f4e5d6c7b8a99a8b7c6d5e4f30211203f4e5d6c7b8a9"}]"#,
                ),
                ok("/containers/9a8b", INSPECT_PODMAN),
            ],
        );
        let containers = list_running(&fake.socket).unwrap();
        assert_eq!(
            (containers[0].name.as_str(), containers[0].pid),
            ("blog", 51377)
        );
    }

    #[test]
    fn a_container_that_stopped_before_inspection_is_skipped() {
        let fake = FakeRuntime::start(
            "gone",
            vec![
                ok("/containers/json", LIST),
                (
                    format!("/containers/{DISTROLESS_ID}"),
                    "404 Not Found",
                    r#"{"message":"No such container"}"#.to_owned(),
                ),
                ok(&format!("/containers/{NODEAPP_ID}/json"), INSPECT_NODEAPP),
                ok(&format!("/containers/{PYAPP_ID}/json"), INSPECT_PYAPP),
            ],
        );
        let names: Vec<_> = list_running(&fake.socket)
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["nodeapp", "pyapp"]);
    }

    #[test]
    fn an_error_status_names_the_status_and_the_daemon_message() {
        let fake = FakeRuntime::start(
            "denied",
            vec![(
                "/containers/json".to_owned(),
                "403 Forbidden",
                r#"{"message":"access denied"}"#.to_owned(),
            )],
        );
        let error = format!("{:#}", list_running(&fake.socket).err().unwrap());
        assert!(
            error.contains("403 Forbidden") && error.contains("access denied"),
            "{error}"
        );
    }

    #[test]
    fn a_missing_socket_is_a_connect_error() {
        let error = list_running(Path::new("/nonexistent/docker.sock"))
            .err()
            .unwrap();
        let io_error = error.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(io_error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn chunked_and_headerless_responses_are_rejected() {
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n[]\r\n0\r\n\r\n";
        assert!(parse_response(chunked).is_err());
        assert!(parse_response(b"HTTP/1.0 200 OK\r\n").is_err());
    }

    #[test]
    fn runtime_is_named_after_the_socket_path() {
        for (socket, want) in [
            ("/run/docker.sock", "docker"),
            ("/run/podman/podman.sock", "podman"),
            ("/run/user/1000/podman/podman.sock", "podman"),
        ] {
            assert_eq!(runtime_name(Path::new(socket)), want, "{socket}");
        }
    }
}
