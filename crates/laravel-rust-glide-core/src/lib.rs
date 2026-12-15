//! Framework-free Rust port of [`league/glide`](https://github.com/thephpleague/glide) 4.2.1:
//! on-the-fly HTTP image manipulation server with constant-time signed URLs, disk caching, and
//! pre-decode security limits. Community package, not affiliated with Laravel.
//!
//! # Quick start
//!
//! ```
//! use laravel_rust_glide_core::{MemoryStorage, Params, Server, ServerConfig, UrlBuilderFactory};
//! use laravel_rust_image_core::Image;
//!
//! let source = MemoryStorage::new();
//! let cache = MemoryStorage::new();
//! let png = Image::create(40, 20)?.to_png()?;
//! source.insert("banner.png", png.into_bytes())?;
//!
//! let mut config = ServerConfig::default();
//! config.signature = Some(laravel_rust_glide_core::Signature::new("test-secret-key")?);
//!
//! let builder = UrlBuilderFactory::create("https://example.test/img", Some("test-secret-key"))?;
//! let mut params = Params::new();
//! params.insert("w".to_owned(), "20".to_owned());
//! params.insert("fm".to_owned(), "png".to_owned());
//! let signed_url = builder.get_url("banner.png", &params)?;
//! assert!(signed_url.contains("s="));
//!
//! let signed_params = config
//!     .signature
//!     .as_ref()
//!     .map(|sig| sig.add_signature("banner.png", &params))
//!     .unwrap_or_default();
//! let server = Server::new(source, cache, config);
//! let response = server.get_image_response("banner.png", &signed_params)?;
//! assert_eq!(response.content_type, "image/png");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod color;
mod dimension;
mod error;
mod http_date;
mod limits;
mod manipulators;
mod params;
mod path;
mod server;
mod signature;
mod storage;
mod url_builder;

pub use color::GlideColor;
pub use dimension::Dimension;
pub use error::GlideError;
pub use http_date::{format_expires_one_year, format_http_date};
pub use limits::SecurityLimits;
pub use manipulators::{
    Api, DEFAULT_API_PARAMS, GLOBAL_API_PARAMS, detect_mime_type, resolve_format, resolve_quality,
};
pub use params::{
    Params, build_sorted_query, params_from, parse_query_string, php_http_build_query, php_urlencode,
};
pub use path::{
    resolve_source_path, resolve_watermark_path, sanitize_prefix, sanitize_relative_path, validate_cache_path,
};
pub use server::{
    CachePathResolver, DEFAULT_CACHE_CONTROL, ImageResponse, Server, ServerConfig, ServerFactory,
};
pub use signature::{Signature, SignatureAlgorithm, SignatureFactory};
pub use storage::{FileMetadata, LocalStorage, MemoryStorage, NoStorage, Storage};
pub use url_builder::{UrlBuilder, UrlBuilderFactory};
