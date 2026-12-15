//! Glide server, cache path generation, preset merging, and HTTP response assembly.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use xxhash_rust::xxh3::xxh3_64;

use crate::error::GlideError;
use crate::http_date::{format_expires_one_year, format_http_date};
use crate::limits::SecurityLimits;
use crate::manipulators::{Api, DEFAULT_API_PARAMS, detect_mime_type};
use crate::params::{Params, build_sorted_query};
use crate::path::{resolve_source_path, sanitize_prefix, validate_cache_path};
use crate::signature::Signature;
use crate::storage::{LocalStorage, NoStorage, Storage};

/// Default `Cache-Control` header returned by Glide responses (`max-age=31536000, public`).
pub const DEFAULT_CACHE_CONTROL: &str = "max-age=31536000, public";

/// Custom cache path resolver callback (`Server::setCachePathCallable`).
pub type CachePathResolver = Arc<dyn Fn(&str, &Params) -> Result<String, GlideError> + Send + Sync>;

/// HTTP image response payload and headers produced by [`Server::get_image_response`].
///
/// Corresponds to PHP `League\Glide\Responses\PsrResponseFactory::create` and `Server::outputImage`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImageResponse {
    /// Encoded image bytes.
    pub bytes: Vec<u8>,
    /// `Content-Type` header (for example `"image/webp"`).
    pub content_type: &'static str,
    /// `Content-Length` in bytes.
    pub content_length: usize,
    /// `Cache-Control` header (`"max-age=31536000, public"`).
    pub cache_control: String,
    /// `Expires` header (`+1 year` in RFC 7231 GMT format).
    pub expires: String,
    /// Strong `ETag` computed from cached bytes (quoted hex XXH3 digest).
    pub etag: String,
    /// Optional `Last-Modified` header in RFC 7231 GMT format when available from storage metadata.
    pub last_modified: Option<String>,
}

impl ImageResponse {
    /// Builds an [`ImageResponse`] from cached bytes and optional last-modified timestamp.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>, now: SystemTime, last_modified: Option<SystemTime>) -> Self {
        let content_type = detect_mime_type(&bytes);
        let content_length = bytes.len();
        let etag = format!("\"{:016x}\"", xxh3_64(&bytes));
        Self {
            bytes,
            content_type,
            content_length,
            cache_control: DEFAULT_CACHE_CONTROL.to_owned(),
            expires: format_expires_one_year(now),
            etag,
            last_modified: last_modified.map(format_http_date),
        }
    }
}

/// Configuration for [`Server`] and [`ServerFactory`].
///
/// Corresponds to the configuration array passed to PHP `League\Glide\ServerFactory::create($config)`.
#[derive(Clone)]
#[non_exhaustive]
pub struct ServerConfig {
    /// URL prefix stripped from incoming image request paths (`base_url`).
    pub base_url: String,
    /// Relative prefix prepended when reading from the source storage (`source_path_prefix`).
    pub source_path_prefix: String,
    /// Relative prefix prepended when reading or writing the cache storage (`cache_path_prefix`).
    pub cache_path_prefix: String,
    /// Optional cache namespace segment isolating servers that share a cache disk and prefix.
    ///
    /// When set, every generated cache path is placed under `<cache_path_prefix>/<cache_namespace>/...`
    /// and [`Server::delete_cache`] deletes only within that namespace. Leave `None` to match
    /// upstream `league/glide` cache paths verbatim.
    pub cache_namespace: Option<String>,
    /// Relative prefix prepended when reading from the watermarks storage (`watermarks_path_prefix`).
    pub watermarks_path_prefix: String,
    /// Group cached manipulations in per-source folders (`group_cache_in_folders`, default `true`).
    pub group_cache_in_folders: bool,
    /// Append file extensions to cache keys (`cache_with_file_extensions`, default `false`).
    pub cache_with_file_extensions: bool,
    /// Default manipulation parameters merged before presets and request parameters (`defaults`).
    pub defaults: Params,
    /// Named preset parameter maps selectable via `p=<name1>,<name2>` (`presets`).
    pub presets: BTreeMap<String, Params>,
    /// Security and resource limits (`max_image_size`, pixel/dimension/byte/zoom/blur caps).
    pub limits: SecurityLimits,
    /// Optional signature verifier enforced before any storage read or manipulation.
    pub signature: Option<Signature>,
    /// Optional custom cache path resolver (`cache_path_callable`).
    pub cache_path_resolver: Option<CachePathResolver>,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("base_url", &self.base_url)
            .field("source_path_prefix", &self.source_path_prefix)
            .field("cache_path_prefix", &self.cache_path_prefix)
            .field("cache_namespace", &self.cache_namespace)
            .field("watermarks_path_prefix", &self.watermarks_path_prefix)
            .field("group_cache_in_folders", &self.group_cache_in_folders)
            .field("cache_with_file_extensions", &self.cache_with_file_extensions)
            .field("defaults", &self.defaults)
            .field("presets", &self.presets)
            .field("limits", &self.limits)
            .field("signature", &self.signature)
            .field("has_cache_path_resolver", &self.cache_path_resolver.is_some())
            .finish()
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            source_path_prefix: String::new(),
            cache_path_prefix: String::new(),
            cache_namespace: None,
            watermarks_path_prefix: String::new(),
            group_cache_in_folders: true,
            cache_with_file_extensions: false,
            defaults: Params::new(),
            presets: BTreeMap::new(),
            limits: SecurityLimits::default(),
            signature: None,
            cache_path_resolver: None,
        }
    }
}

impl ServerConfig {
    /// Resolves the normalized source path (`Server::getSourcePath`).
    pub fn resolve_source_path(&self, path: &str) -> Result<String, GlideError> {
        resolve_source_path(path, &self.base_url, &self.source_path_prefix)
    }

    /// Merges defaults, comma-separated presets (`p`), and explicit `params`, then filters to
    /// recognized Glide API parameters (`Server::getAllParams`).
    #[must_use]
    pub fn get_all_params(&self, params: &Params) -> Params {
        let mut merged = self.defaults.clone();
        if let Some(p_val) = params.get("p") {
            for preset_name in p_val.split(',') {
                if let Some(preset) = self.presets.get(preset_name) {
                    for (k, v) in preset {
                        merged.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        for (k, v) in params {
            merged.insert(k.clone(), v.clone());
        }
        merged.retain(|k, _| DEFAULT_API_PARAMS.contains(&k.as_str()));
        merged
    }

    /// Computes the cache key path for `path` and `params` (`Server::getCachePath`).
    ///
    /// Uses `xxh3` (64-bit, 16 lowercase hex chars) over `source_path + "?" + sorted_query`,
    /// stripping `s` and `p`, matching PHP `league/glide` 4.2.1. Every returned cache path is
    /// validated against path traversal and absolute escapes.
    pub fn resolve_cache_path(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        if let Some(resolver) = &self.cache_path_resolver {
            let mut custom = validate_cache_path(&resolver(path, params)?)?;
            if let Some(ns) = &self.cache_namespace {
                let clean_ns = sanitize_prefix(ns)?;
                if !clean_ns.is_empty() {
                    custom = format!("{clean_ns}/{custom}");
                }
            }
            return validate_cache_path(&custom);
        }

        let mut source_path = self.resolve_source_path(path)?;
        let source_prefix = sanitize_prefix(&self.source_path_prefix)?;
        if !source_prefix.is_empty()
            && let Some(stripped) = source_path.strip_prefix(&format!("{source_prefix}/"))
        {
            source_path = stripped.to_owned();
        }

        let mut all = self.get_all_params(params);
        all.remove("s");
        all.remove("p");

        let query = build_sorted_query(&all);
        let hash_input = format!("{source_path}?{query}");
        let mut cached_path = format!("{:016x}", xxh3_64(hash_input.as_bytes()));

        if self.group_cache_in_folders {
            cached_path = format!("{source_path}/{cached_path}");
        }

        if let Some(ns) = &self.cache_namespace {
            let clean_ns = sanitize_prefix(ns)?;
            if !clean_ns.is_empty() {
                cached_path = format!("{clean_ns}/{cached_path}");
            }
        }

        let cache_prefix = sanitize_prefix(&self.cache_path_prefix)?;
        if !cache_prefix.is_empty() {
            cached_path = format!("{cache_prefix}/{cached_path}");
        }

        if self.cache_with_file_extensions {
            let ext = resolve_safe_cache_extension(all.get("fm").map(String::as_str), path);
            cached_path.push('.');
            cached_path.push_str(ext);
        }

        validate_cache_path(&cached_path)
    }

    /// Computes the cache folder path for `delete_cache`, failing if `group_cache_in_folders` is
    /// false or when a custom `cache_path_resolver` is configured.
    pub fn resolve_cache_dir_for_delete(&self, path: &str) -> Result<String, GlideError> {
        if !self.group_cache_in_folders || self.cache_path_resolver.is_some() {
            return Err(GlideError::CacheDeletionUnsupported);
        }
        let sample_cache_path = self.resolve_cache_path(path, &Params::new())?;
        let parent = Path::new(&sample_cache_path)
            .parent()
            .and_then(Path::to_str)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| GlideError::InvalidPath("cannot resolve cache directory".to_owned()))?;
        validate_cache_path(parent)
    }

    /// Builds an [`Api`] instance configured with this server's limits and watermarks prefix.
    #[must_use]
    pub fn api(&self) -> Api {
        Api::new(self.limits.clone()).with_watermarks_path_prefix(self.watermarks_path_prefix.clone())
    }
}

/// On-the-fly image manipulation server corresponding to PHP `League\Glide\Server`.
#[derive(Debug)]
pub struct Server<S, C, W = NoStorage> {
    source: S,
    cache: C,
    watermarks: W,
    config: ServerConfig,
}

impl<S: Storage, C: Storage> Server<S, C, NoStorage> {
    /// Creates a server with source and cache storage backends and default configuration.
    #[must_use]
    pub fn new(source: S, cache: C, config: ServerConfig) -> Self {
        Self {
            source,
            cache,
            watermarks: NoStorage,
            config,
        }
    }
}

impl<S: Storage, C: Storage, W: Storage> Server<S, C, W> {
    /// Creates a server with source, cache, and watermarks storage backends.
    #[must_use]
    pub fn with_watermarks(source: S, cache: C, watermarks: W, config: ServerConfig) -> Self {
        Self {
            source,
            cache,
            watermarks,
            config,
        }
    }

    /// Returns the server configuration.
    #[must_use]
    pub const fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// Returns a mutable reference to the server configuration.
    pub fn config_mut(&mut self) -> &mut ServerConfig {
        &mut self.config
    }

    /// Returns the source storage backend.
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    /// Returns the cache storage backend.
    #[must_use]
    pub const fn cache(&self) -> &C {
        &self.cache
    }

    /// Returns the watermarks storage backend.
    #[must_use]
    pub const fn watermarks(&self) -> &W {
        &self.watermarks
    }

    /// Returns the manipulation [`Api`] for this server.
    #[must_use]
    pub fn api(&self) -> Api {
        self.config.api()
    }

    /// Resolves the normalized source path (`Server::getSourcePath`).
    pub fn get_source_path(&self, path: &str) -> Result<String, GlideError> {
        self.config.resolve_source_path(path)
    }

    /// Checks whether the source image exists (`Server::sourceFileExists`).
    pub fn source_file_exists(&self, path: &str) -> Result<bool, GlideError> {
        let source_path = self.get_source_path(path)?;
        self.source.exists(&source_path)
    }

    /// Computes the cache path for `path` and `params` (`Server::getCachePath`).
    pub fn get_cache_path(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        self.config.resolve_cache_path(path, params)
    }

    /// Checks whether a cached manipulation exists (`Server::cacheFileExists`).
    pub fn cache_file_exists(&self, path: &str, params: &Params) -> Result<bool, GlideError> {
        let cache_path = self.get_cache_path(path, params)?;
        self.cache.exists(&cache_path)
    }

    /// Deletes all cached manipulations for `path` (`Server::deleteCache`).
    ///
    /// Fails with [`GlideError::CacheDeletionUnsupported`] when `group_cache_in_folders` is `false`.
    pub fn delete_cache(&self, path: &str) -> Result<(), GlideError> {
        let dir = self.config.resolve_cache_dir_for_delete(path)?;
        self.cache.delete_dir(&dir)
    }

    /// Merges defaults, presets, and explicit `params` (`Server::getAllParams`).
    #[must_use]
    pub fn get_all_params(&self, params: &Params) -> Params {
        self.config.get_all_params(params)
    }

    /// Validates the request signature (if configured) before performing any disk or image work.
    pub fn validate_signature(&self, path: &str, params: &Params) -> Result<(), GlideError> {
        if let Some(sig) = &self.config.signature {
            sig.validate_request(path, params)?;
        }
        Ok(())
    }

    /// Generates and caches the manipulated image, returning its cache path (`Server::makeImage`).
    ///
    /// If a [`Signature`] is configured on [`ServerConfig`], verifies it in constant time first.
    pub fn make_image(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        self.validate_signature(path, params)?;

        let all_params = self.get_all_params(params);
        self.config.limits.pre_check_params(&all_params)?;

        let source_path = self.get_source_path(path)?;
        let cache_path = self.get_cache_path(path, params)?;

        if self.cache.exists(&cache_path)? {
            return Ok(cache_path);
        }

        if !self.source.exists(&source_path)? {
            return Err(GlideError::FileNotFound(source_path));
        }

        let source_bytes = self
            .source
            .read_bounded(&source_path, self.config.limits.max_input_bytes)?;

        let encoded = self
            .api()
            .run_with_watermarks(&source_bytes, &all_params, &self.watermarks)?;

        self.config.limits.check_output_bytes(encoded.size())?;
        self.cache.write(&cache_path, encoded.to_bytes())?;
        Ok(cache_path)
    }

    /// Generates (or loads from cache) and returns the image bytes plus HTTP headers
    /// (`Server::getImageResponse` / `PsrResponseFactory::create`).
    pub fn get_image_response(&self, path: &str, params: &Params) -> Result<ImageResponse, GlideError> {
        let cache_path = self.make_image(path, params)?;
        let bytes = self
            .cache
            .read_bounded(&cache_path, self.config.limits.max_output_bytes)?;
        let last_modified = self
            .cache
            .metadata(&cache_path)
            .ok()
            .and_then(|m| m.last_modified);
        Ok(ImageResponse::from_bytes(bytes, SystemTime::now(), last_modified))
    }

    /// Generates (or loads from cache) and returns a Base64 data URI (`Server::getImageAsBase64`).
    pub fn get_image_as_base64(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        let cache_path = self.make_image(path, params)?;
        let bytes = self
            .cache
            .read_bounded(&cache_path, self.config.limits.max_output_bytes)?;
        let mime = detect_mime_type(&bytes);
        Ok(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
    }
}

/// Restricts optional cache filename extensions to Glide's supported raster output formats so
/// upload-derived source names can never assign active script or document extensions (such as
/// `.html` or `.js`) to cached raster bytes.
fn resolve_safe_cache_extension(fm: Option<&str>, path: &str) -> &'static str {
    let candidate = fm
        .filter(|s| !s.is_empty())
        .or_else(|| Path::new(path).extension().and_then(std::ffi::OsStr::to_str))
        .unwrap_or("");
    match candidate.to_ascii_lowercase().as_str() {
        "jpg" | "pjpg" => "jpg",
        "jpeg" => "jpeg",
        "png" => "png",
        "gif" => "gif",
        "webp" => "webp",
        "avif" => "avif",
        _ => "jpg",
    }
}

/// Factory corresponding to PHP `League\Glide\ServerFactory`.
#[derive(Clone, Copy, Debug)]
pub struct ServerFactory;

impl ServerFactory {
    /// Creates a local-disk [`Server`] rooted at `source_dir` and `cache_dir` (`ServerFactory::create`).
    pub fn create_local(
        source_dir: impl AsRef<Path>,
        cache_dir: impl AsRef<Path>,
        config: ServerConfig,
    ) -> Result<Server<LocalStorage, LocalStorage, NoStorage>, GlideError> {
        let source = LocalStorage::new(source_dir)?;
        let cache = LocalStorage::new(cache_dir)?;
        Ok(Server::new(source, cache, config))
    }

    /// Creates a local-disk [`Server`] with a dedicated confined `watermarks_dir`.
    pub fn create_local_with_watermarks(
        source_dir: impl AsRef<Path>,
        cache_dir: impl AsRef<Path>,
        watermarks_dir: impl AsRef<Path>,
        config: ServerConfig,
    ) -> Result<Server<LocalStorage, LocalStorage, LocalStorage>, GlideError> {
        let source = LocalStorage::new(source_dir)?;
        let cache = LocalStorage::new(cache_dir)?;
        let watermarks = LocalStorage::new(watermarks_dir)?;
        Ok(Server::with_watermarks(source, cache, watermarks, config))
    }
}
