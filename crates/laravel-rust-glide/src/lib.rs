//! Rust port of [`league/glide`](https://github.com/thephpleague/glide) 4.2.1 for
//! [Laravel for Rust](https://github.com/laravel/rust-framework): on-the-fly HTTP image
//! manipulation server with constant-time signed URLs, configured storage disks, presets, and a
//! URL helper. Community package, not affiliated with Laravel.
//!
//! # Quick start
//!
//! ```no_run
//! use laravel::Application;
//! use laravel::config::Env;
//! use laravel_rust_glide::{
//!     GlideConfig, GlideServiceProvider, GlideUrl, params_from, routes_from_config,
//! };
//!
//! // Loads GLIDE_SIGN_KEY, GLIDE_ROUTE_PREFIX, disks, and limits from the environment;
//! // fails closed if GLIDE_SIGN_KEY is unset.
//! let env = Env::from_iter(std::env::vars());
//! let glide_config = GlideConfig::from_env(&env)?
//!     .with_default("fm", "webp")
//!     .with_preset("thumb", params_from([("w", "200"), ("h", "200"), ("fit", "crop")]));
//!
//! let url_helper = GlideUrl::from_config(&glide_config)?;
//! let signed_url = url_helper.preset("avatars/cat.png", "thumb")?;
//! assert!(signed_url.starts_with("/img/avatars/cat.png?p=thumb&s="));
//!
//! let route_config = glide_config.clone();
//! let _builder = Application::configure()
//!     .with_config(move |config, _| {
//!         config.set(glide_config);
//!     })
//!     .with_providers(|providers| {
//!         providers.add(GlideServiceProvider);
//!     })
//!     .with_routing(move |routing, _| {
//!         routing.routes(move |route| {
//!             routes_from_config(route, &route_config);
//!         });
//!     });
//! # Ok::<(), laravel_rust_glide::GlideError>(())
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod config;
mod http;
mod provider;
mod server;
mod url;

pub use config::GlideConfig;
pub use http::{
    GlideController, error_to_response, into_conditional_http_response, into_http_response,
    parse_query_params, routes, routes_from_config,
};
pub use provider::{GlideServiceProvider, configured_server, configured_url};
pub use server::GlideServer;
pub use url::{GlideUrl, glide_url};

pub use laravel_rust_glide_core::{
    Api, CachePathResolver, DEFAULT_API_PARAMS, DEFAULT_CACHE_CONTROL, Dimension, FileMetadata,
    GLOBAL_API_PARAMS, GlideColor, GlideError, ImageResponse, LocalStorage, MemoryStorage, NoStorage, Params,
    SecurityLimits, Server, ServerConfig, ServerFactory, Signature, SignatureAlgorithm, SignatureFactory,
    Storage, UrlBuilder, UrlBuilderFactory, build_sorted_query, detect_mime_type, format_expires_one_year,
    format_http_date, params_from, parse_query_string, php_http_build_query, php_urlencode, resolve_format,
    resolve_quality, resolve_source_path, resolve_watermark_path, sanitize_prefix, sanitize_relative_path,
    validate_cache_path,
};

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_glide::version().is_empty());
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
