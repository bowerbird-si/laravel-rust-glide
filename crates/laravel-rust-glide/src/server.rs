//! Async Laravel disk-backed Glide image server with bounded concurrency and miss coalescing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::StreamExt as _;
use laravel::storage::{self, Disk, NotFound, TooLarge};
use laravel_rust_glide_core::{
    GlideError, ImageResponse, Params, ServerConfig, detect_mime_type, resolve_watermark_path,
};
use tokio::sync::{Semaphore, watch};
use xxhash_rust::xxh3::xxh3_64;

use crate::config::GlideConfig;

const MAX_ETAG_SIDECAR_BYTES: u64 = 192;

#[derive(Clone, Debug)]
enum SharedRenderError {
    MissingPath,
    InvalidPath(String),
    InvalidBaseUrl,
    MissingSignature,
    InvalidSignature,
    FileNotFound(String),
    InvalidFormat(String),
    UnsupportedFormat(String),
    LimitExceeded(String),
    CacheDeletionUnsupported,
    InvalidConfig(String),
    Filesystem(String),
    Image(String),
}

impl SharedRenderError {
    fn from_glide(err: &GlideError) -> Self {
        match err {
            GlideError::MissingPath => Self::MissingPath,
            GlideError::InvalidPath(s) => Self::InvalidPath(s.clone()),
            GlideError::InvalidBaseUrl => Self::InvalidBaseUrl,
            GlideError::MissingSignature => Self::MissingSignature,
            GlideError::InvalidSignature => Self::InvalidSignature,
            GlideError::FileNotFound(s) => Self::FileNotFound(s.clone()),
            GlideError::InvalidFormat(s) => Self::InvalidFormat(s.clone()),
            GlideError::UnsupportedFormat(s) => Self::UnsupportedFormat(s.clone()),
            GlideError::LimitExceeded(s) => Self::LimitExceeded(s.clone()),
            GlideError::CacheDeletionUnsupported => Self::CacheDeletionUnsupported,
            GlideError::InvalidConfig(s) => Self::InvalidConfig(s.clone()),
            GlideError::Filesystem(s) => Self::Filesystem(s.clone()),
            GlideError::Image(e) => Self::Image(e.to_string()),
            other => Self::Filesystem(other.to_string()),
        }
    }

    fn into_glide(self) -> GlideError {
        match self {
            Self::MissingPath => GlideError::MissingPath,
            Self::InvalidPath(s) => GlideError::InvalidPath(s),
            Self::InvalidBaseUrl => GlideError::InvalidBaseUrl,
            Self::MissingSignature => GlideError::MissingSignature,
            Self::InvalidSignature => GlideError::InvalidSignature,
            Self::FileNotFound(s) => GlideError::FileNotFound(s),
            Self::InvalidFormat(s) => GlideError::InvalidFormat(s),
            Self::UnsupportedFormat(s) => GlideError::UnsupportedFormat(s),
            Self::LimitExceeded(s) => GlideError::LimitExceeded(s),
            Self::CacheDeletionUnsupported => GlideError::CacheDeletionUnsupported,
            Self::InvalidConfig(s) => GlideError::InvalidConfig(s),
            Self::Filesystem(s) => GlideError::Filesystem(s),
            Self::Image(s) => GlideError::Filesystem(format!("image processing failed: {s}")),
        }
    }
}

type InFlightResult = Result<String, SharedRenderError>;
type InFlightMap = HashMap<String, watch::Receiver<Option<InFlightResult>>>;

/// Async Glide image server backed by Laravel for Rust [`Disk`] instances.
///
/// Verifies URL signatures in constant time and validates pre-decode [`laravel_rust_glide_core::SecurityLimits`]
/// before reading any disk object, coalesces concurrent misses for the same cache key through a
/// shared render operation, bounds parallel renders with a semaphore, and runs CPU-bound raster
/// manipulation on a blocking task.
#[derive(Clone, Debug)]
pub struct GlideServer {
    source: Disk,
    cache: Disk,
    watermarks: Option<Disk>,
    config: ServerConfig,
    render_semaphore: Arc<Semaphore>,
    in_flight: Arc<Mutex<InFlightMap>>,
}

impl GlideServer {
    /// Creates a server from explicit Laravel source and cache [`Disk`] handles.
    #[must_use]
    pub fn new(source: Disk, cache: Disk, config: ServerConfig) -> Self {
        let permits = config.limits.max_concurrent_renders.max(1);
        Self {
            source,
            cache,
            watermarks: None,
            config,
            render_semaphore: Arc::new(Semaphore::new(permits)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Creates a server with a dedicated watermarks [`Disk`] handle.
    #[must_use]
    pub fn with_watermarks(source: Disk, cache: Disk, watermarks: Disk, config: ServerConfig) -> Self {
        let permits = config.limits.max_concurrent_renders.max(1);
        Self {
            source,
            cache,
            watermarks: Some(watermarks),
            config,
            render_semaphore: Arc::new(Semaphore::new(permits)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Resolves configured Laravel disks from [`GlideConfig`] and constructs a [`GlideServer`].
    pub fn from_config(config: &GlideConfig) -> Result<Self, GlideError> {
        let server_config = config.server_config()?;
        let source = storage::disk(&config.source_disk)
            .map_err(|e| GlideError::InvalidConfig(format!("invalid source disk: {e}")))?;
        let cache = storage::disk(&config.cache_disk)
            .map_err(|e| GlideError::InvalidConfig(format!("invalid cache disk: {e}")))?;
        let watermarks = match &config.watermarks_disk {
            Some(name) => Some(
                storage::disk(name)
                    .map_err(|e| GlideError::InvalidConfig(format!("invalid watermarks disk: {e}")))?,
            ),
            None => None,
        };
        let permits = server_config.limits.max_concurrent_renders.max(1);
        Ok(Self {
            source,
            cache,
            watermarks,
            config: server_config,
            render_semaphore: Arc::new(Semaphore::new(permits)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Returns the underlying [`ServerConfig`].
    #[must_use]
    pub const fn config(&self) -> &ServerConfig {
        &self.config
    }

    /// Validates the request signature in constant time when signing is enabled.
    pub fn validate_signature(&self, path: &str, params: &Params) -> Result<(), GlideError> {
        if let Some(sig) = &self.config.signature {
            sig.validate_request(path, params)?;
        }
        Ok(())
    }

    /// Resolves the normalized source path (`Server::getSourcePath`).
    pub fn get_source_path(&self, path: &str) -> Result<String, GlideError> {
        self.config.resolve_source_path(path)
    }

    /// Computes the cache key path (`Server::getCachePath`).
    pub fn get_cache_path(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        self.config.resolve_cache_path(path, params)
    }

    /// Merges defaults, presets, and explicit parameters (`Server::getAllParams`).
    #[must_use]
    pub fn get_all_params(&self, params: &Params) -> Params {
        self.config.get_all_params(params)
    }

    /// Checks whether the source image exists on the source disk.
    pub async fn source_file_exists(&self, path: &str) -> Result<bool, GlideError> {
        let source_path = self.get_source_path(path)?;
        self.source
            .exists(&source_path)
            .await
            .map_err(|e| GlideError::Filesystem(format!("source exists check failed: {e}")))
    }

    /// Checks whether a cached manipulation exists on the cache disk.
    pub async fn cache_file_exists(&self, path: &str, params: &Params) -> Result<bool, GlideError> {
        let cache_path = self.get_cache_path(path, params)?;
        self.cache
            .exists(&cache_path)
            .await
            .map_err(|e| GlideError::Filesystem(format!("cache exists check failed: {e}")))
    }

    /// Deletes all cached manipulations for `path` (`Server::deleteCache`).
    ///
    /// Deletes only direct leaf files inside the per-source cache directory so calling
    /// `delete_cache("photos")` never removes cached variants of `photos/cat.jpg`.
    pub async fn delete_cache(&self, path: &str) -> Result<(), GlideError> {
        let dir = self.config.resolve_cache_dir_for_delete(path)?;
        let mut files = self.cache.files(&dir);
        let mut to_delete = Vec::new();
        while let Some(entry) = files.next().await {
            match entry {
                Ok(file_path) => to_delete.push(file_path),
                Err(err) if err.downcast_ref::<NotFound>().is_some() => return Ok(()),
                Err(err) => {
                    return Err(GlideError::Filesystem(format!(
                        "cache listing failed for `{dir}`: {err}"
                    )));
                }
            }
        }
        for file_path in to_delete {
            if let Err(err) = self.cache.delete(&file_path).await
                && err.downcast_ref::<NotFound>().is_none()
            {
                return Err(GlideError::Filesystem(format!(
                    "cache deletion failed for `{file_path}`: {err}"
                )));
            }
        }
        Ok(())
    }

    /// Checks a stored cache validator (`ETag` and `Last-Modified`) without reading or hashing
    /// the cached image body.
    ///
    /// Enforces merged-parameter limits and `max_output_bytes` first, and verifies that the
    /// sidecar matches the cached object's current `(size, last_modified)` generation before
    /// accepting it. Returns `Ok(None)` when the object is uncached or the validator cannot be
    /// verified against the current object generation.
    pub async fn cached_validator(
        &self,
        path: &str,
        params: &Params,
    ) -> Result<Option<(String, Option<SystemTime>)>, GlideError> {
        let all_params = self.get_all_params(params);
        self.config.limits.pre_check_params(&all_params)?;

        let cache_path = self.get_cache_path(path, params)?;
        let metadata = match self.cache.metadata(&cache_path).await {
            Ok(meta) => meta,
            Err(err) if err.downcast_ref::<NotFound>().is_some() => return Ok(None),
            Err(err) => return Err(map_disk_read_error(err, &cache_path)),
        };

        if metadata.size > self.config.limits.max_output_bytes as u64 {
            return Err(GlideError::LimitExceeded(format!(
                "cached output size {} exceeds maximum {} bytes",
                metadata.size, self.config.limits.max_output_bytes
            )));
        }

        // Require a modification timestamp to bind the sidecar to the exact cached object version.
        let Some(mtime) = metadata.last_modified else {
            return Ok(None);
        };

        let sidecar = etag_sidecar_path(&cache_path);
        let raw = match self.cache.get_with_limit(&sidecar, MAX_ETAG_SIDECAR_BYTES).await {
            Ok(bytes) => bytes,
            Err(_) => return Ok(None),
        };
        let Ok(text) = std::str::from_utf8(&raw) else {
            return Ok(None);
        };
        let Some((etag, sidecar_size, sidecar_mtime)) = parse_bound_sidecar(text) else {
            return Ok(None);
        };
        if sidecar_size == metadata.size && sidecar_mtime == format_mtime_token(mtime) {
            Ok(Some((etag, Some(mtime))))
        } else {
            Ok(None)
        }
    }

    /// Generates and caches the manipulated image on the cache disk, returning its cache path.
    ///
    /// Checks signatures in constant time and validates parameter limits before reading any disk,
    /// coalesces concurrent cold misses onto a single detached render-and-publish task, and
    /// enforces bounded render concurrency.
    pub async fn make_image(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        self.validate_signature(path, params)?;

        let all_params = self.get_all_params(params);
        self.config.limits.pre_check_params(&all_params)?;

        let source_path = self.get_source_path(path)?;
        let cache_path = self.get_cache_path(path, params)?;

        if self
            .cache
            .exists(&cache_path)
            .await
            .map_err(|e| GlideError::Filesystem(format!("cache lookup failed: {e}")))?
        {
            return Ok(cache_path);
        }

        // Atomically join an existing in-flight render or register and spawn a new detached one.
        let mut rx = {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = guard.get(&cache_path) {
                existing.clone()
            } else {
                let (tx, rx) = watch::channel(None);
                guard.insert(cache_path.clone(), rx.clone());
                let server = self.clone();
                let key = cache_path.clone();
                let src_path = source_path.clone();
                let render_params = all_params.clone();
                laravel::task::spawn(async move {
                    let _flight_guard = InFlightGuard {
                        in_flight: Arc::clone(&server.in_flight),
                        key: key.clone(),
                    };
                    let outcome = server
                        .render_and_publish(&src_path, &key, render_params)
                        .await
                        .map_err(|err| SharedRenderError::from_glide(&err));
                    let _ = tx.send(Some(outcome));
                });
                rx
            }
        };

        // `watch::Receiver::wait_for` observes the retained final value even if the spawned
        // render finished before this follower reached `.await`.
        let awaited = rx.wait_for(|slot| slot.is_some()).await;
        match awaited {
            Ok(guard) => match guard.as_ref() {
                Some(Ok(path)) => Ok(path.clone()),
                Some(Err(err)) => Err(err.clone().into_glide()),
                None => Err(GlideError::Filesystem(
                    "in-flight image render completed without a result".to_owned(),
                )),
            },
            Err(_) => Err(GlideError::Filesystem(
                "in-flight image render task exited unexpectedly".to_owned(),
            )),
        }
    }

    async fn render_and_publish(
        &self,
        source_path: &str,
        cache_path: &str,
        all_params: Params,
    ) -> Result<String, GlideError> {
        let permit = Arc::clone(&self.render_semaphore)
            .acquire_owned()
            .await
            .map_err(|_| GlideError::Filesystem("render semaphore closed".to_owned()))?;

        // Re-check cache after acquiring ownership and a render permit.
        if self
            .cache
            .exists(cache_path)
            .await
            .map_err(|e| GlideError::Filesystem(format!("cache lookup failed: {e}")))?
        {
            return Ok(cache_path.to_owned());
        }

        let source_bytes = self
            .source
            .get_with_limit(source_path, self.config.limits.max_input_bytes as u64)
            .await
            .map_err(|err| map_disk_read_error(err, source_path))?;

        // Load watermark bytes strictly from the dedicated watermarks disk if requested.
        let watermark_bytes = if let (Some(wm_disk), Some(mark)) =
            (&self.watermarks, all_params.get("mark").filter(|m| !m.is_empty()))
        {
            let wm_path = resolve_watermark_path(mark, &self.config.watermarks_path_prefix)?;
            match wm_disk
                .get_with_limit(&wm_path, self.config.limits.max_watermark_bytes as u64)
                .await
            {
                Ok(bytes) => Some(bytes.to_vec()),
                Err(err) if err.downcast_ref::<NotFound>().is_some() => None,
                Err(err) => return Err(map_disk_read_error(err, &wm_path)),
            }
        } else {
            // Still validate `mark` path syntax even when no watermarks disk is configured.
            if let Some(mark) = all_params.get("mark").filter(|m| !m.is_empty()) {
                let _ = resolve_watermark_path(mark, &self.config.watermarks_path_prefix)?;
            }
            None
        };

        let api = self.config.api();
        let src_vec = source_bytes.to_vec();
        // Move the semaphore permit into the blocking task so render capacity is retained until
        // the blocking worker finishes.
        let encoded = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            api.run_with_watermark_bytes(&src_vec, &all_params, watermark_bytes.as_deref())
        })
        .await
        .map_err(|e| GlideError::Filesystem(format!("image worker failed: {e}")))??;

        self.config.limits.check_output_bytes(encoded.size())?;
        let out_bytes = encoded.into_bytes();
        let expected_size = out_bytes.len() as u64;
        let etag = format!("\"{:016x}\"", xxh3_64(&out_bytes));

        self.cache
            .put(cache_path, out_bytes)
            .await
            .map_err(|e| GlideError::Filesystem(format!("Could not write the image `{cache_path}`: {e}")))?;

        // Bind the validator sidecar to the written object's `(size, last_modified)` so a stale
        // sidecar can never validate a replacement object.
        if let Ok(meta) = self.cache.metadata(cache_path).await
            && meta.size == expected_size
            && let Some(mtime) = meta.last_modified
        {
            let sidecar = etag_sidecar_path(cache_path);
            let payload = format_bound_sidecar(&etag, meta.size, mtime);
            let _ = self.cache.put(&sidecar, payload.into_bytes()).await;
        }

        Ok(cache_path.to_owned())
    }

    /// Generates (or loads from cache) the manipulated image and response headers.
    pub async fn get_image_response(&self, path: &str, params: &Params) -> Result<ImageResponse, GlideError> {
        let cache_path = self.make_image(path, params).await?;
        let bytes = self
            .cache
            .get_with_limit(&cache_path, self.config.limits.max_output_bytes as u64)
            .await
            .map_err(|err| map_disk_read_error(err, &cache_path))?;
        let meta = self.cache.metadata(&cache_path).await.ok();
        let last_modified = meta.as_ref().and_then(|m| m.last_modified);
        let response = ImageResponse::from_bytes(bytes.to_vec(), SystemTime::now(), last_modified);
        if let Some(meta) = meta
            && meta.size == response.content_length as u64
            && let Some(mtime) = meta.last_modified
        {
            let expected = format_bound_sidecar(&response.etag, meta.size, mtime);
            let sidecar = etag_sidecar_path(&cache_path);
            let current = self
                .cache
                .get_with_limit(&sidecar, MAX_ETAG_SIDECAR_BYTES)
                .await
                .ok();
            if current.as_deref() != Some(expected.as_bytes()) {
                let _ = self.cache.put(&sidecar, expected.into_bytes()).await;
            }
        }
        Ok(response)
    }

    /// Generates (or loads from cache) a Base64 data URI (`Server::getImageAsBase64`).
    pub async fn get_image_as_base64(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        let cache_path = self.make_image(path, params).await?;
        let bytes = self
            .cache
            .get_with_limit(&cache_path, self.config.limits.max_output_bytes as u64)
            .await
            .map_err(|err| map_disk_read_error(err, &cache_path))?;
        let mime = detect_mime_type(&bytes);
        Ok(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
    }
}

struct InFlightGuard {
    in_flight: Arc<Mutex<InFlightMap>>,
    key: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(&self.key);
    }
}

fn etag_sidecar_path(cache_path: &str) -> String {
    format!("{cache_path}.etag")
}

fn format_mtime_token(time: SystemTime) -> String {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => format!("{}.{:09}", d.as_secs(), d.subsec_nanos()),
        Err(_) => "0.000000000".to_owned(),
    }
}

fn format_bound_sidecar(etag: &str, size: u64, mtime: SystemTime) -> String {
    format!("{etag}|{size}|{}", format_mtime_token(mtime))
}

fn parse_bound_sidecar(raw: &str) -> Option<(String, u64, String)> {
    let mut parts = raw.trim().split('|');
    let etag = parts.next()?;
    let size_str = parts.next()?;
    let mtime_token = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !(etag.starts_with('"') && etag.ends_with('"') && etag.len() >= 2) {
        return None;
    }
    let size: u64 = size_str.parse().ok()?;
    Some((etag.to_owned(), size, mtime_token.to_owned()))
}

fn map_disk_read_error(err: laravel::Error, path: &str) -> GlideError {
    if err.downcast_ref::<NotFound>().is_some() {
        return GlideError::FileNotFound(path.to_owned());
    }
    if err.downcast_ref::<TooLarge>().is_some() {
        return GlideError::LimitExceeded(format!("file `{path}` exceeds byte size limit"));
    }
    GlideError::Filesystem(format!("Could not read the image `{path}`: {err}"))
}
