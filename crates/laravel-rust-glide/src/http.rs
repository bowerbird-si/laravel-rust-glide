//! HTTP route registration, controller, query parsing, and Axum/Laravel response conversion.

use std::time::SystemTime;

use laravel::axum::http::StatusCode;
use laravel::axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, EXPIRES, HeaderValue, IF_NONE_MATCH, LAST_MODIFIED,
    X_CONTENT_TYPE_OPTIONS,
};
use laravel::axum::response::{IntoResponse, Response};
use laravel::container::Inject;
use laravel::http::Request;
use laravel::routing::Router;
use laravel_rust_glide_core::{
    DEFAULT_CACHE_CONTROL, GlideError, ImageResponse, Params, SecurityLimits, format_expires_one_year,
    format_http_date, parse_query_string,
};

use crate::config::GlideConfig;
use crate::server::GlideServer;

/// Parses a raw URL query string into a [`Params`] map while enforcing [`SecurityLimits`]
/// (`max_query_bytes`, wire-level `max_params`, `max_param_value_bytes`, and no duplicate `s`).
pub fn parse_query_params(raw_query: Option<&str>, limits: &SecurityLimits) -> Result<Params, GlideError> {
    parse_query_string(raw_query, limits)
}

/// Converts a core [`ImageResponse`] into a Laravel HTTP [`Response`].
///
/// Sets `Content-Type`, `Content-Length`, `Cache-Control`, `Expires`, `ETag`, optional
/// `Last-Modified`, and `X-Content-Type-Options: nosniff`.
#[must_use]
pub fn into_http_response(image: ImageResponse) -> Response {
    into_conditional_http_response(image, None)
}

/// Converts a core [`ImageResponse`] into a Laravel HTTP [`Response`], returning `304 Not Modified`
/// when `if_none_match` matches the response `ETag`.
#[must_use]
pub fn into_conditional_http_response(image: ImageResponse, if_none_match: Option<&str>) -> Response {
    if let Some(inm) = if_none_match
        && etag_matches(inm, &image.etag)
    {
        return not_modified_response(
            &image.cache_control,
            &image.expires,
            &image.etag,
            image.last_modified.as_deref(),
        );
    }

    let ImageResponse {
        bytes,
        content_type,
        content_length,
        cache_control,
        expires,
        etag,
        last_modified,
        ..
    } = image;

    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(content_length));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    apply_cache_headers(headers, &cache_control, &expires, &etag, last_modified.as_deref());
    response
}

fn not_modified_response(
    cache_control: &str,
    expires: &str,
    etag: &str,
    last_modified: Option<&str>,
) -> Response {
    let mut response = StatusCode::NOT_MODIFIED.into_response();
    apply_cache_headers(
        response.headers_mut(),
        cache_control,
        expires,
        etag,
        last_modified,
    );
    response
}

fn apply_cache_headers(
    headers: &mut laravel::axum::http::HeaderMap,
    cache_control: &str,
    expires: &str,
    etag: &str,
    last_modified: Option<&str>,
) {
    if let Ok(val) = HeaderValue::from_str(cache_control) {
        headers.insert(CACHE_CONTROL, val);
    }
    if let Ok(val) = HeaderValue::from_str(expires) {
        headers.insert(EXPIRES, val);
    }
    if let Ok(val) = HeaderValue::from_str(etag) {
        headers.insert(ETAG, val);
    }
    if let Some(lm) = last_modified
        && let Ok(val) = HeaderValue::from_str(lm)
    {
        headers.insert(LAST_MODIFIED, val);
    }
}

fn etag_matches(header: &str, etag: &str) -> bool {
    if header.trim() == "*" {
        return true;
    }
    header.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == etag || candidate.strip_prefix("W/") == Some(etag)
    })
}

/// Maps a [`GlideError`] into an HTTP error response with safe, fixed public error bodies
/// (never leaking filesystem paths or internal error details).
#[must_use]
pub fn error_to_response(err: &GlideError) -> Response {
    match err {
        GlideError::MissingSignature | GlideError::InvalidSignature => {
            (StatusCode::FORBIDDEN, "Invalid or missing image signature.").into_response()
        }
        GlideError::MissingPath | GlideError::FileNotFound(_) => {
            (StatusCode::NOT_FOUND, "Image not found.").into_response()
        }
        GlideError::InvalidPath(_)
        | GlideError::InvalidBaseUrl
        | GlideError::InvalidFormat(_)
        | GlideError::UnsupportedFormat(_)
        | GlideError::LimitExceeded(_) => (StatusCode::BAD_REQUEST, "Invalid image request.").into_response(),
        GlideError::CacheDeletionUnsupported
        | GlideError::InvalidConfig(_)
        | GlideError::Filesystem(_)
        | GlideError::Image(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "Image processing failed.").into_response()
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "Image processing failed.").into_response(),
    }
}

/// HTTP controller serving signed on-the-fly Glide images.
#[derive(Clone, Copy, Debug)]
pub struct GlideController;

impl GlideController {
    /// Route handler for `GET <prefix>/{*path}` resolving [`GlideServer`] from the container.
    ///
    /// Signs and validates against the full request path (`request.path()`), matching
    /// [`crate::GlideUrl`] and PHP `League\Glide\Urls\UrlBuilder`.
    pub async fn show(server: Inject<GlideServer>, request: Request) -> Response {
        let max_query_bytes = server.config().limits.max_query_bytes;
        if let Some(query) = request.uri().query()
            && query.len() > max_query_bytes
        {
            return error_to_response(&GlideError::LimitExceeded(format!(
                "query string length {} exceeds maximum {max_query_bytes} bytes",
                query.len()
            )));
        }
        let path = request.path().to_owned();
        let raw_query = request.uri().query().map(str::to_owned);
        let if_none_match = request.header(IF_NONE_MATCH).map(str::to_owned);
        Self::serve(&server, &path, raw_query.as_deref(), if_none_match.as_deref()).await
    }

    /// Serves a Glide image request directly from a [`GlideServer`] reference.
    pub async fn serve(
        server: &GlideServer,
        request_path: &str,
        raw_query: Option<&str>,
        if_none_match: Option<&str>,
    ) -> Response {
        let params = match parse_query_params(raw_query, &server.config().limits) {
            Ok(p) => p,
            Err(err) => return error_to_response(&err),
        };

        // Verify signature before any disk I/O or decoding.
        if let Err(err) = server.validate_signature(request_path, &params) {
            return error_to_response(&err);
        }

        // Fast-path conditional validation using the generation-bound validator sidecar without
        // reading or hashing the cached image body. Parameter and output-size limits are enforced
        // inside `cached_validator` before returning `304 Not Modified`.
        if let Some(inm) = if_none_match {
            match server.cached_validator(request_path, &params).await {
                Ok(Some((etag, last_modified))) if etag_matches(inm, &etag) => {
                    let expires = format_expires_one_year(SystemTime::now());
                    let lm = last_modified.map(format_http_date);
                    return not_modified_response(DEFAULT_CACHE_CONTROL, &expires, &etag, lm.as_deref());
                }
                Ok(_) => {}
                Err(err) => return error_to_response(&err),
            }
        }

        match server.get_image_response(request_path, &params).await {
            Ok(image) => into_conditional_http_response(image, if_none_match),
            Err(err) => error_to_response(&err),
        }
    }
}

/// Registers the Glide image serving route `GET <prefix>/{*path}` on `router`.
///
/// Example: `laravel_rust_glide::routes(route, "/img");` mounts `GET /img/{*path}`.
pub fn routes(router: &mut Router, prefix: &str) {
    let trimmed = prefix.trim_matches('/');
    let pattern = if trimmed.is_empty() {
        "/{*path}".to_owned()
    } else {
        format!("/{trimmed}/{{*path}}")
    };
    router.get(&pattern, GlideController::show);
}

/// Registers the Glide image serving route using [`GlideConfig::route_prefix`].
pub fn routes_from_config(router: &mut Router, config: &GlideConfig) {
    routes(router, &config.route_prefix);
}
