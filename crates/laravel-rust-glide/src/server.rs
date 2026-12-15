//! Async Laravel disk-backed Glide image server with bounded concurrency and miss coalescing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::StreamExt as _;
use laravel::storage::{self, Disk, NotFound, TooLarge};
use laravel_rust_glide_core::{
    GlideError, ImageResponse, Params, ServerConfig, detect_mime_type, resolve_watermark_path,
};
use tokio::sync::{Notify, Semaphore};
use xxhash_rust::xxh3::xxh3_64;

use crate::config::GlideConfig;

const MAX_ETAG_SIDECAR_BYTES: u64 = 128;

/// Async Glide image server backed by Laravel for Rust [`Disk`] instances.
///
/// Verifies URL signatures in constant time and validates pre-decode [`laravel_rust_glide_core::SecurityLimits`]
/// before reading any disk object, coalesces concurrent misses for the same cache key, bounds
/// parallel renders with a semaphore, and runs CPU-bound raster manipulation on a blocking task.
#[derive(Clone, Debug)]
pub struct GlideServer {
    source: Disk,
    cache: Disk,
    watermarks: Option<Disk>,
    config: ServerConfig,
    render_semaphore: Arc<Semaphore>,
    in_flight: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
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
    /// Returns `Ok(None)` when the object or its validator sidecar is not cached yet.
    pub async fn cached_validator(
        &self,
        path: &str,
        params: &Params,
    ) -> Result<Option<(String, Option<SystemTime>)>, GlideError> {
        let cache_path = self.get_cache_path(path, params)?;
        let metadata = match self.cache.metadata(&cache_path).await {
            Ok(meta) => meta,
            Err(err) if err.downcast_ref::<NotFound>().is_some() => return Ok(None),
            Err(err) => return Err(map_disk_read_error(err, &cache_path)),
        };

        let sidecar = etag_sidecar_path(&cache_path);
        let raw = match self.cache.get_with_limit(&sidecar, MAX_ETAG_SIDECAR_BYTES).await {
            Ok(bytes) => bytes,
            Err(err) if err.downcast_ref::<NotFound>().is_some() => return Ok(None),
            Err(_) => return Ok(None),
        };
        let Ok(text) = std::str::from_utf8(&raw) else {
            return Ok(None);
        };
        let trimmed = text.trim();
        if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
            Ok(Some((trimmed.to_owned(), metadata.last_modified)))
        } else {
            Ok(None)
        }
    }

    /// Generates and caches the manipulated image on the cache disk, returning its cache path.
    ///
    /// Checks signatures in constant time and validates parameter limits before reading any disk,
    /// coalesces concurrent cold misses by cache key, and enforces bounded render concurrency.
    pub async fn make_image(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        self.validate_signature(path, params)?;

        let all_params = self.get_all_params(params);
        self.config.limits.pre_check_params(&all_params)?;

        let source_path = self.get_source_path(path)?;
        let cache_path = self.get_cache_path(path, params)?;

        loop {
            if self
                .cache
                .exists(&cache_path)
                .await
                .map_err(|e| GlideError::Filesystem(format!("cache lookup failed: {e}")))?
            {
                return Ok(cache_path);
            }

            let existing_waiter = {
                let mut guard = self
                    .in_flight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(notify) = guard.get(&cache_path) {
                    Some(Arc::clone(notify))
                } else {
                    let notify = Arc::new(Notify::new());
                    guard.insert(cache_path.clone(), notify);
                    None
                }
            };

            if let Some(notify) = existing_waiter {
                notify.notified().await;
                continue;
            }

            let _flight_guard = InFlightGuard {
                in_flight: Arc::clone(&self.in_flight),
                key: cache_path.clone(),
            };

            let permit = Arc::clone(&self.render_semaphore)
                .acquire_owned()
                .await
                .map_err(|_| GlideError::Filesystem("render semaphore closed".to_owned()))?;

            // Re-check cache after acquiring ownership and a render permit.
            if self
                .cache
                .exists(&cache_path)
                .await
                .map_err(|e| GlideError::Filesystem(format!("cache lookup failed: {e}")))?
            {
                return Ok(cache_path);
            }

            let source_bytes = self
                .source
                .get_with_limit(&source_path, self.config.limits.max_input_bytes as u64)
                .await
                .map_err(|err| map_disk_read_error(err, &source_path))?;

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
            let render_params = all_params.clone();
            // Move the semaphore permit into the blocking task so client disconnects never
            // release render capacity before the worker actually finishes.
            let encoded = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                api.run_with_watermark_bytes(&src_vec, &render_params, watermark_bytes.as_deref())
            })
            .await
            .map_err(|e| GlideError::Filesystem(format!("image worker failed: {e}")))??;

            self.config.limits.check_output_bytes(encoded.size())?;
            let out_bytes = encoded.into_bytes();
            let etag = format!("\"{:016x}\"", xxh3_64(&out_bytes));

            self.cache.put(&cache_path, out_bytes).await.map_err(|e| {
                GlideError::Filesystem(format!("Could not write the image `{cache_path}`: {e}"))
            })?;

            // Best-effort validator sidecar so conditional `If-None-Match` requests avoid re-reading
            // and re-hashing cached image bytes.
            let sidecar = etag_sidecar_path(&cache_path);
            let _ = self.cache.put(&sidecar, etag.into_bytes()).await;

            return Ok(cache_path);
        }
    }

    /// Generates (or loads from cache) the manipulated image and response headers.
    pub async fn get_image_response(&self, path: &str, params: &Params) -> Result<ImageResponse, GlideError> {
        let cache_path = self.make_image(path, params).await?;
        let bytes = self
            .cache
            .get_with_limit(&cache_path, self.config.limits.max_output_bytes as u64)
            .await
            .map_err(|err| map_disk_read_error(err, &cache_path))?;
        let last_modified = self.cache.last_modified(&cache_path).await.ok().flatten();
        let response = ImageResponse::from_bytes(bytes.to_vec(), SystemTime::now(), last_modified);
        let sidecar = etag_sidecar_path(&cache_path);
        if !self.cache.exists(&sidecar).await.unwrap_or(true) {
            let _ = self.cache.put(&sidecar, response.etag.as_bytes().to_vec()).await;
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
    in_flight: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    key: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(notify) = guard.remove(&self.key) {
            notify.notify_waiters();
        }
    }
}

fn etag_sidecar_path(cache_path: &str) -> String {
    format!("{cache_path}.etag")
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
