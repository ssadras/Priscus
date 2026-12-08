//! Unauthenticated downloads for enrolling hosts: the agent installer and the agent binaries.
//! They hold no secrets, and a host has no credentials before it is installed.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::AppState;

const INSTALLER: &str = include_str!("../../../deploy/install-agent.sh");
const INSTALLER_SERVER_PLACEHOLDER: &str = "__PRISCUS_SERVER__";

/// Exact names only, so no request can reach another file or leave the agents directory.
const AGENT_FILES: [&str; 3] = [
    "priscus-agent-x86_64",
    "priscus-agent-aarch64",
    "SHA256SUMS",
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/install-agent.sh", get(installer))
        .route("/agent/{file}", get(agent_file))
}

async fn installer(State(state): State<AppState>) -> Response {
    let script = INSTALLER.replace(
        INSTALLER_SERVER_PLACEHOLDER,
        state.config.public_url.trim_end_matches('/'),
    );
    ([(header::CONTENT_TYPE, "text/x-shellscript")], script).into_response()
}

async fn agent_file(State(state): State<AppState>, Path(file): Path<String>) -> Response {
    if !AGENT_FILES.contains(&file.as_str()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = state.config.agents_dir.join(&file);
    match tokio::task::spawn_blocking(move || std::fs::read(path)).await {
        Ok(Ok(bytes)) => {
            ([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installer_writes_the_shipped_agent_unit() {
        let unit = include_str!("../../../deploy/systemd/priscus-agent.service");
        let heredoc_start = INSTALLER
            .find("priscus-agent.service\" <<'UNIT'\n")
            .expect("the installer writes the agent unit");
        let body = &INSTALLER[heredoc_start..];
        let body = &body[body.find('\n').unwrap() + 1..];
        let body = &body[..body.find("\nUNIT\n").unwrap() + 1];
        assert_eq!(body, unit);
    }
}
