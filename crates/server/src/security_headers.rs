//! Headers every response carries, whichever router produced it.

use axum::extract::{Request, State};
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

use crate::AppState;

/// The dashboard's own `<meta>` policy carries the script hash and the content sources. A
/// `<meta>` policy ignores `frame-ancestors` and has no `base-uri` or `form-action` fallback,
/// so those come from here. Both policies apply, which makes the result the stricter of the two.
const HTML_POLICY: &str = "frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

/// Nothing but the dashboard renders anything, so every other response loads nothing.
const DATA_POLICY: &str = "default-src 'none'; frame-ancestors 'none'";

const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), payment=(), usb=(), \
     accelerometer=(), gyroscope=(), magnetometer=()";

const HSTS: &str = "max-age=31536000";

const PERMISSIONS_POLICY_HEADER: HeaderName = HeaderName::from_static("permissions-policy");
const OPENER_POLICY_HEADER: HeaderName = HeaderName::from_static("cross-origin-opener-policy");
const RESOURCE_POLICY_HEADER: HeaderName = HeaderName::from_static("cross-origin-resource-policy");

pub async fn apply(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"text/html"));
    let headers = response.headers_mut();
    let csp = if is_html { HTML_POLICY } else { DATA_POLICY };
    let mut set = |name: HeaderName, value: &'static str| {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    };
    set(header::CONTENT_SECURITY_POLICY, csp);
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::REFERRER_POLICY, "no-referrer");
    set(PERMISSIONS_POLICY_HEADER, PERMISSIONS_POLICY);
    set(OPENER_POLICY_HEADER, "same-origin");
    set(RESOURCE_POLICY_HEADER, "same-origin");
    if state.config.is_https() {
        set(header::STRICT_TRANSPORT_SECURITY, HSTS);
    }
    if is_api {
        set(header::CACHE_CONTROL, "no-store");
    }
    response
}
