//! The embedded dashboard: static files from `web/build/` and the single-page-app fallback.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

pub(crate) struct Asset {
    path: &'static str,
    content_type: &'static str,
    raw: &'static [u8],
    brotli: Option<&'static [u8]>,
    gzip: Option<&'static [u8]>,
}

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

const IMMUTABLE_PREFIX: &str = "/_app/immutable/";
const APP_PREFIX: &str = "/_app/";
const INDEX: &str = "/index.html";

/// Paths owned by other routers; an unknown one is a plain 404, never the dashboard.
const SERVER_PATHS: [&str; 4] = ["/api/", "/healthz", "/agent/", "/install-agent.sh"];

/// SvelteKit's own `<meta>` policy carries the script hash and the sources. A `<meta>` policy
/// ignores `frame-ancestors`, and cannot set the directives that do not fall back to `default-src`.
const HTML_POLICY: &str = "frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

pub async fn serve(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = uri.path();
    if SERVER_PATHS.iter().any(|prefix| path.starts_with(prefix)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let asset = match find(path) {
        Some(asset) => asset,
        None if path.starts_with(APP_PREFIX) => return StatusCode::NOT_FOUND.into_response(),
        None => find(INDEX).expect("the build always contains index.html"),
    };
    respond(asset, &headers)
}

fn find(path: &str) -> Option<&'static Asset> {
    ASSETS
        .binary_search_by(|asset| asset.path.cmp(path))
        .ok()
        .map(|index| &ASSETS[index])
}

fn respond(asset: &Asset, request_headers: &HeaderMap) -> Response {
    let accepted = request_headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let (encoding, body) = match (asset.brotli, asset.gzip) {
        (Some(body), _) if accepts(accepted, "br") => (Some("br"), body),
        (_, Some(body)) if accepts(accepted, "gzip") => (Some("gzip"), body),
        _ => (None, asset.raw),
    };
    let is_html = asset.content_type.starts_with("text/html");
    let cache_control = if asset.path.starts_with(IMMUTABLE_PREFIX) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    let mut response = Response::new(Body::from(body));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(asset.content_type),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Some(encoding) = encoding {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }
    if is_html {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(HTML_POLICY),
        );
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
    }
    response
}

/// Whether `Accept-Encoding` lists `coding` with a non-zero quality.
fn accepts(header: &str, coding: &str) -> bool {
    header.split(',').any(|entry| {
        let mut parts = entry.split(';');
        let name = parts.next().unwrap_or_default().trim();
        let refused = parts.any(|parameter| {
            parameter
                .trim()
                .strip_prefix("q=")
                .is_some_and(|quality| quality.trim().parse::<f32>() == Ok(0.0))
        });
        name.eq_ignore_ascii_case(coding) && !refused
    })
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use tower::ServiceExt;

    use super::*;

    async fn get(path: &str, accept_encoding: &str) -> Response {
        let request = axum::http::Request::get(path)
            .header(header::ACCEPT_ENCODING, accept_encoding)
            .body(Body::empty())
            .unwrap();
        Router::new()
            .fallback(serve)
            .oneshot(request)
            .await
            .unwrap()
    }

    #[test]
    fn accept_encoding_honours_quality_zero() {
        assert!(accepts("gzip, br;q=0.8", "br"));
        assert!(accepts("GZIP", "gzip"));
        assert!(!accepts("br;q=0, gzip", "br"));
        assert!(!accepts("", "gzip"));
    }

    #[test]
    fn assets_are_sorted_for_the_lookup() {
        assert!(ASSETS.windows(2).all(|pair| pair[0].path < pair[1].path));
    }

    #[tokio::test]
    async fn unknown_paths_get_the_dashboard_with_security_headers() {
        let response = get("/hosts/7", "").await;
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(headers[header::CONTENT_SECURITY_POLICY], HTML_POLICY);
        assert!(!headers.contains_key(header::CONTENT_ENCODING));
    }

    #[tokio::test]
    async fn the_best_accepted_encoding_wins() {
        let response = get("/", "gzip, br").await;
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "br");
        let response = get("/", "gzip").await;
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
    }

    #[tokio::test]
    async fn server_paths_and_missing_build_files_are_not_the_dashboard() {
        for path in ["/api/v1/nothing", "/agent/other", "/_app/immutable/gone.js"] {
            assert_eq!(
                get(path, "").await.status(),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
    }
}
