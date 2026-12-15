//! HTTP route registration, controller, query parsing, and Axum/Laravel response conversion.

use laravel::axum::http::StatusCode;
use laravel::axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, EXPIRES, HeaderValue, IF_NONE_MATCH, LAST_MODIFIED,
    X_CONTENT_TYPE_OPTIONS,
};
use laravel::axum::response::{IntoResponse, Response};
use laravel::container::Inject;
use laravel::http::Request;
use laravel::routing::Router;
use laravel_rust_glide_core::{GlideError, ImageResponse, Params, SecurityLimits};

use crate::server::GlideServer;

/// Parses a raw URL query string into a [`Params`] map while enforcing [`SecurityLimits`]
/// (`max_params` and `max_param_value_bytes`) up front.
pub fn parse_query_params(raw_query: Option<&str>, limits: &SecurityLimits) -> Result<Params, GlideError> {
    let mut params = Params::new();
    let Some(query) = raw_query else {
        return Ok(params);
    };
    if query.is_empty() {
        return Ok(params);
    }

    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if params.len() >= limits.max_params && !params.contains_key(key.as_ref()) {
            return Err(GlideError::LimitExceeded(format!(
                "parameter count exceeds maximum {}",
                limits.max_params
            )));
        }
        if key.len() > 64 || value.len() > limits.max_param_value_bytes {
            return Err(GlideError::LimitExceeded(format!(
                "parameter `{key}` exceeds maximum length"
            )));
        }
        params.insert(key.into_owned(), value.into_owned());
    }
    Ok(params)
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
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        apply_cache_headers(response.headers_mut(), &image);
        return response;
    }

    let content_type = HeaderValue::from_static(image.content_type);
    let content_length = HeaderValue::from(image.content_length);
    let mut response = image.bytes.clone().into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, content_type);
    headers.insert(CONTENT_LENGTH, content_length);
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    apply_cache_headers(headers, &image);
    response
}

fn apply_cache_headers(headers: &mut laravel::axum::http::HeaderMap, image: &ImageResponse) {
    if let Ok(val) = HeaderValue::from_str(&image.cache_control) {
        headers.insert(CACHE_CONTROL, val);
    }
    if let Ok(val) = HeaderValue::from_str(&image.expires) {
        headers.insert(EXPIRES, val);
    }
    if let Ok(val) = HeaderValue::from_str(&image.etag) {
        headers.insert(ETAG, val);
    }
    if let Some(lm) = &image.last_modified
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
