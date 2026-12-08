use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use http_body_util::BodyExt;
use priscus_server::config::Config;
use priscus_server::db::Db;
use priscus_server::{AppState, app};
use tower::ServiceExt;

async fn get(config_text: &str, path: &str) -> Response<Body> {
    let state = AppState::new(
        Db::open_memory().unwrap(),
        Config::parse(config_text).unwrap(),
    );
    app(state)
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

/// A fresh directory per test: the workspace has no tempfile dependency.
fn agents_dir(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("priscus-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn text(response: Response<Body>) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn installer_is_served_with_the_public_url_filled_in() {
    let response = get(
        "public_url = \"https://priscus.internal:8443/\"",
        "/install-agent.sh",
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/x-shellscript"
    );
    let script = text(response).await;
    assert!(script.contains("server=\"https://priscus.internal:8443\""));
    assert!(!script.contains("__PRISCUS_SERVER__"));
}

#[test]
fn installer_embeds_the_shipped_agent_units() {
    let script = include_str!("../../../deploy/install-agent.sh");
    for unit in [
        include_str!("../../../deploy/systemd/priscus-agent.service"),
        include_str!("../../../deploy/systemd/priscus-agent.timer"),
    ] {
        assert!(
            script.contains(unit),
            "installer unit text differs from deploy/systemd"
        );
    }
}

#[tokio::test]
async fn listed_agent_files_are_served_from_the_agents_dir() {
    let dir = agents_dir("served");
    std::fs::write(dir.join("priscus-agent-x86_64"), b"binary").unwrap();
    let config = format!("agents_dir = {dir:?}");
    let response = get(&config, "/agent/priscus-agent-x86_64").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(text(response).await, "binary");
}

#[tokio::test]
async fn other_names_and_missing_files_are_not_found() {
    let dir = agents_dir("hidden");
    std::fs::write(dir.join("secret.txt"), b"no").unwrap();
    let config = format!("agents_dir = {dir:?}");
    for path in [
        "/agent/secret.txt",
        "/agent/..%2Fsecret.txt",
        "/agent/priscus-agent-aarch64",
        "/agent/SHA256SUMS",
    ] {
        let response = get(&config, path).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}
