use axum::http::HeaderValue;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName};
use tower_http::cors::{Any, CorsLayer};

/// Permit authenticated JSON requests and stream reconnects from configured origins.
pub(crate) fn build_cors_layer(cors_origin: Option<String>) -> crate::error::ApiResult<CorsLayer> {
    // Keep the same preflight policy for a specific origin and for the wildcard.
    let layer = CorsLayer::new().allow_methods(Any).allow_headers([
        AUTHORIZATION,
        CONTENT_TYPE,
        HeaderName::from_static("last-event-id"),
    ]);
    match cors_origin.as_deref() {
        None => Ok(layer),
        Some("*") => Ok(layer.allow_origin(Any)),
        Some(origin) => {
            // Parse the configured origin before accepting requests.
            let header_value = HeaderValue::from_str(origin).map_err(|err| {
                crate::error::ApiError::invalid_argument(format!(
                    "invalid --cors-origin value {origin}: {err}"
                ))
            })?;
            Ok(layer.allow_origin(header_value))
        }
    }
}
