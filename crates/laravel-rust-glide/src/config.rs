//! Typed Laravel configuration for `laravel-rust-glide`.

use std::collections::BTreeMap;
use std::fmt;

use laravel::config::Env;
use laravel_rust_glide_core::{
    GlideError, Params, SecurityLimits, ServerConfig, Signature, SignatureAlgorithm, UrlBuilder,
    UrlBuilderFactory, sanitize_prefix,
};
use xxhash_rust::xxh3::xxh3_64;

/// Typed Laravel configuration for the Glide image manipulation server and URL helper.
///
/// Enforces signed URLs by default (`require_signature = true`) so untrusted HTTP requests cannot
/// trigger arbitrary image transformations unless a valid signing key (`GLIDE_SIGN_KEY`) is present.
#[derive(Clone)]
#[non_exhaustive]
pub struct GlideConfig {
    /// Configured Laravel storage disk name for source images (default: `"local"`).
    pub source_disk: String,
    /// Configured Laravel storage disk name for cached images (default: `"local"`).
    pub cache_disk: String,
    /// Optional configured Laravel storage disk name for watermarks (default: `None`).
    pub watermarks_disk: Option<String>,
    /// Relative prefix within `source_disk` (default: `""`).
    pub source_path_prefix: String,
    /// Relative prefix within `cache_disk` (default: `"glide-cache"`).
    pub cache_path_prefix: String,
    /// Optional explicit cache namespace isolating servers that share a cache disk and prefix.
    ///
    /// When `None` (the default), [`Self::server_config`] derives a deterministic namespace from
    /// `source_disk`, `source_path_prefix`, `watermarks_disk`, and `watermarks_path_prefix` so
    /// distinct configurations sharing a cache disk never serve each other's cached objects. Set
    /// `Some(String::new())` to opt out of namespacing.
    pub cache_namespace: Option<String>,
    /// Relative prefix within `watermarks_disk` (default: `""`).
    pub watermarks_path_prefix: String,
    /// Route prefix mounted by [`crate::routes`] (default: `"/img"`).
    pub route_prefix: String,
    /// Base URL used by [`crate::GlideUrl`] and stripped by the server (default: `"/img"`).
    pub base_url: String,
    /// Secret key used to sign and verify image URLs (`GLIDE_SIGN_KEY`).
    pub sign_key: Option<String>,
    /// Whether incoming requests must carry a valid signature (`true` by default).
    pub require_signature: bool,
    /// Signature algorithm (`SignatureAlgorithm::HmacSha256` by default).
    pub signature_algorithm: SignatureAlgorithm,
    /// Group cached manipulations in per-source folders (`true` by default).
    pub group_cache_in_folders: bool,
    /// Append output format extensions to cache filenames (`false` by default).
    pub cache_with_file_extensions: bool,
    /// Default manipulation parameters applied to every request.
    pub defaults: Params,
    /// Named manipulation presets selectable via `p=<name>`.
    pub presets: BTreeMap<String, Params>,
    /// Resource and pixel-bomb limits enforced before decoding and during manipulation.
    pub limits: SecurityLimits,
}

impl fmt::Debug for GlideConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlideConfig")
            .field("source_disk", &self.source_disk)
            .field("cache_disk", &self.cache_disk)
            .field("watermarks_disk", &self.watermarks_disk)
            .field("source_path_prefix", &self.source_path_prefix)
            .field("cache_path_prefix", &self.cache_path_prefix)
            .field("cache_namespace", &self.cache_namespace)
            .field("watermarks_path_prefix", &self.watermarks_path_prefix)
            .field("route_prefix", &self.route_prefix)
            .field("base_url", &self.base_url)
            .field("sign_key", &self.sign_key.as_ref().map(|_| "[REDACTED]"))
            .field("require_signature", &self.require_signature)
            .field("signature_algorithm", &self.signature_algorithm)
            .field("group_cache_in_folders", &self.group_cache_in_folders)
            .field("cache_with_file_extensions", &self.cache_with_file_extensions)
            .field("defaults", &self.defaults)
            .field("presets", &self.presets)
            .field("limits", &self.limits)
            .finish()
    }
}

impl Default for GlideConfig {
    fn default() -> Self {
        Self {
            source_disk: "local".to_owned(),
            cache_disk: "local".to_owned(),
            watermarks_disk: None,
            source_path_prefix: String::new(),
            cache_path_prefix: "glide-cache".to_owned(),
            cache_namespace: None,
            watermarks_path_prefix: String::new(),
            route_prefix: "/img".to_owned(),
            base_url: "/img".to_owned(),
            sign_key: None,
            require_signature: true,
            signature_algorithm: SignatureAlgorithm::HmacSha256,
            group_cache_in_folders: true,
            cache_with_file_extensions: false,
            defaults: Params::new(),
            presets: BTreeMap::new(),
            limits: SecurityLimits::default(),
        }
    }
}

impl GlideConfig {
    /// Loads Glide configuration from environment variables.
    ///
    /// Recognized variables:
    /// `GLIDE_SOURCE_DISK`, `GLIDE_CACHE_DISK`, `GLIDE_WATERMARKS_DISK`,
    /// `GLIDE_SOURCE_PATH_PREFIX`, `GLIDE_CACHE_PATH_PREFIX`, `GLIDE_CACHE_NAMESPACE`,
    /// `GLIDE_WATERMARKS_PATH_PREFIX`, `GLIDE_ROUTE_PREFIX`, `GLIDE_BASE_URL`, `GLIDE_SIGN_KEY`,
    /// `GLIDE_REQUIRE_SIGNATURE`, `GLIDE_SIGNATURE_ALGORITHM` (`hmac-sha256` or `legacy-md5`),
    /// `GLIDE_GROUP_CACHE_IN_FOLDERS`, `GLIDE_CACHE_WITH_FILE_EXTENSIONS`,
    /// `GLIDE_MAX_IMAGE_SIZE`, `GLIDE_MAX_WIDTH`, `GLIDE_MAX_HEIGHT`, `GLIDE_MAX_PIXELS`,
    /// `GLIDE_MAX_INPUT_BYTES`, `GLIDE_MAX_OUTPUT_BYTES`, `GLIDE_MAX_WATERMARK_BYTES`,
    /// `GLIDE_MAX_QUERY_BYTES`, `GLIDE_MAX_CONCURRENT_RENDERS`, `GLIDE_MAX_DPR`, `GLIDE_MAX_ZOOM`,
    /// `GLIDE_MAX_BLUR`, `GLIDE_MAX_WATERMARK_DIMENSION`, `GLIDE_MAX_BORDER_WIDTH`.
    pub fn from_env(env: &Env) -> Result<Self, GlideError> {
        let mut config = Self::default();
        if let Some(v) = env.get::<String>("GLIDE_SOURCE_DISK") {
            config.source_disk = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_CACHE_DISK") {
            config.cache_disk = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_WATERMARKS_DISK")
            && !v.trim().is_empty()
        {
            config.watermarks_disk = Some(v);
        }
        if let Some(v) = env.get::<String>("GLIDE_SOURCE_PATH_PREFIX") {
            config.source_path_prefix = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_CACHE_PATH_PREFIX") {
            config.cache_path_prefix = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_CACHE_NAMESPACE") {
            config.cache_namespace = Some(v);
        }
        if let Some(v) = env.get::<String>("GLIDE_WATERMARKS_PATH_PREFIX") {
            config.watermarks_path_prefix = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_ROUTE_PREFIX") {
            config.route_prefix = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_BASE_URL") {
            config.base_url = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_SIGN_KEY")
            && !v.is_empty()
        {
            config.sign_key = Some(v);
        }
        if let Some(v) = env.get::<bool>("GLIDE_REQUIRE_SIGNATURE") {
            config.require_signature = v;
        }
        if let Some(v) = env.get::<String>("GLIDE_SIGNATURE_ALGORITHM") {
            config.signature_algorithm = match v.to_ascii_lowercase().as_str() {
                "hmac-sha256" | "hmac_sha256" => SignatureAlgorithm::HmacSha256,
                "legacy-md5" | "legacy_md5" => SignatureAlgorithm::LegacyMd5,
                other => {
                    return Err(GlideError::InvalidConfig(format!(
                        "unsupported GLIDE_SIGNATURE_ALGORITHM `{other}`"
                    )));
                }
            };
        }
        if let Some(v) = env.get::<bool>("GLIDE_GROUP_CACHE_IN_FOLDERS") {
            config.group_cache_in_folders = v;
        }
        if let Some(v) = env.get::<bool>("GLIDE_CACHE_WITH_FILE_EXTENSIONS") {
            config.cache_with_file_extensions = v;
        }
        if let Some(v) = env.get::<u64>("GLIDE_MAX_IMAGE_SIZE") {
            config.limits.max_image_size = Some(v);
        }
        if let Some(v) = env.get::<u32>("GLIDE_MAX_WIDTH") {
            config.limits.max_width = v;
        }
        if let Some(v) = env.get::<u32>("GLIDE_MAX_HEIGHT") {
            config.limits.max_height = v;
        }
        if let Some(v) = env.get::<u64>("GLIDE_MAX_PIXELS") {
            config.limits.max_pixels = v;
        }
        if let Some(v) = env.get::<usize>("GLIDE_MAX_INPUT_BYTES") {
            config.limits.max_input_bytes = v;
        }
        if let Some(v) = env.get::<usize>("GLIDE_MAX_OUTPUT_BYTES") {
            config.limits.max_output_bytes = v;
        }
        if let Some(v) = env.get::<usize>("GLIDE_MAX_WATERMARK_BYTES") {
            config.limits.max_watermark_bytes = v;
        }
        if let Some(v) = env.get::<usize>("GLIDE_MAX_QUERY_BYTES") {
            config.limits.max_query_bytes = v;
        }
        if let Some(v) = env.get::<usize>("GLIDE_MAX_CONCURRENT_RENDERS") {
            config.limits.max_concurrent_renders = v;
        }
        if let Some(v) = env.get::<f64>("GLIDE_MAX_DPR") {
            config.limits.max_dpr = v;
        }
        if let Some(v) = env.get::<f64>("GLIDE_MAX_ZOOM") {
            config.limits.max_zoom = v;
        }
        if let Some(v) = env.get::<u32>("GLIDE_MAX_BLUR") {
            config.limits.max_blur = v;
        }
        if let Some(v) = env.get::<u32>("GLIDE_MAX_WATERMARK_DIMENSION") {
            config.limits.max_watermark_dimension = v;
        }
        if let Some(v) = env.get::<u32>("GLIDE_MAX_BORDER_WIDTH") {
            config.limits.max_border_width = v;
        }
        Ok(config)
    }

    /// Registers a named manipulation preset (selectable via `p=<name>`).
    #[must_use]
    pub fn with_preset(mut self, name: impl Into<String>, params: Params) -> Self {
        self.presets.insert(name.into(), params);
        self
    }

    /// Sets a default manipulation parameter merged before presets and request parameters.
    #[must_use]
    pub fn with_default(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.defaults.insert(key.into(), value.into());
        self
    }

    /// Validates configuration invariants before constructing a server or URL helper.
    pub fn validate(&self) -> Result<(), GlideError> {
        if self.source_disk.trim().is_empty() {
            return Err(GlideError::InvalidConfig(
                "source_disk must not be empty".to_owned(),
            ));
        }
        if self.cache_disk.trim().is_empty() {
            return Err(GlideError::InvalidConfig(
                "cache_disk must not be empty".to_owned(),
            ));
        }
        let _ = sanitize_prefix(&self.source_path_prefix)?;
        let _ = sanitize_prefix(&self.cache_path_prefix)?;
        let _ = sanitize_prefix(&self.watermarks_path_prefix)?;
        if let Some(ns) = &self.cache_namespace {
            let _ = sanitize_prefix(ns)?;
        }
        if self.require_signature && self.sign_key.as_deref().unwrap_or("").is_empty() {
            return Err(GlideError::InvalidConfig(
                "GLIDE_SIGN_KEY is required when require_signature is enabled".to_owned(),
            ));
        }
        if self.limits.max_output_bytes == 0 {
            return Err(GlideError::InvalidConfig(
                "limits.max_output_bytes must be greater than zero".to_owned(),
            ));
        }
        if self.limits.max_query_bytes == 0 {
            return Err(GlideError::InvalidConfig(
                "limits.max_query_bytes must be greater than zero".to_owned(),
            ));
        }
        if self.limits.max_concurrent_renders == 0 {
            return Err(GlideError::InvalidConfig(
                "limits.max_concurrent_renders must be greater than zero".to_owned(),
            ));
        }
        if !self.limits.max_dpr.is_finite() || self.limits.max_dpr <= 0.0 || self.limits.max_dpr > 8.0 {
            return Err(GlideError::InvalidConfig(
                "limits.max_dpr must be finite and within (0.0, 8.0]".to_owned(),
            ));
        }
        if !self.limits.max_zoom.is_finite() || self.limits.max_zoom < 1.0 {
            return Err(GlideError::InvalidConfig(
                "limits.max_zoom must be finite and >= 1.0".to_owned(),
            ));
        }
        Ok(())
    }

    /// Builds the core [`Signature`] verifier/signer when a signing key is configured.
    pub fn signature(&self) -> Result<Option<Signature>, GlideError> {
        self.validate()?;
        match self.sign_key.as_deref() {
            Some(key) if !key.is_empty() => {
                Ok(Some(Signature::with_algorithm(key, self.signature_algorithm)?))
            }
            _ => Ok(None),
        }
    }

    /// Converts this Laravel config into a framework-free [`ServerConfig`].
    pub fn server_config(&self) -> Result<ServerConfig, GlideError> {
        self.validate()?;
        let mut cfg = ServerConfig::default();
        cfg.base_url = extract_base_path(&self.base_url);
        cfg.source_path_prefix = self.source_path_prefix.clone();
        cfg.cache_path_prefix = self.cache_path_prefix.clone();
        cfg.cache_namespace = match &self.cache_namespace {
            Some(ns) if ns.is_empty() => None,
            Some(ns) => Some(sanitize_prefix(ns)?),
            None => Some(self.derive_cache_namespace()?),
        };
        cfg.watermarks_path_prefix = self.watermarks_path_prefix.clone();
        cfg.group_cache_in_folders = self.group_cache_in_folders;
        cfg.cache_with_file_extensions = self.cache_with_file_extensions;
        cfg.defaults = self.defaults.clone();
        cfg.presets = self.presets.clone();
        cfg.limits = self.limits.clone();
        cfg.signature = if self.require_signature {
            self.signature()?
        } else {
            None
        };
        Ok(cfg)
    }

    /// Builds a [`UrlBuilder`] using this config's `base_url`, `sign_key`, and `signature_algorithm`.
    pub fn url_builder(&self) -> Result<UrlBuilder, GlideError> {
        self.validate()?;
        UrlBuilderFactory::create_with_algorithm(
            &self.base_url,
            self.sign_key.as_deref().filter(|k| !k.is_empty()),
            self.signature_algorithm,
        )
    }

    fn derive_cache_namespace(&self) -> Result<String, GlideError> {
        let src_prefix = sanitize_prefix(&self.source_path_prefix)?;
        let wm_disk = self.watermarks_disk.as_deref().unwrap_or("");
        let wm_prefix = sanitize_prefix(&self.watermarks_path_prefix)?;
        let mut buf = Vec::with_capacity(
            self.source_disk.len() + src_prefix.len() + wm_disk.len() + wm_prefix.len() + 32,
        );
        for part in [
            self.source_disk.as_str(),
            src_prefix.as_str(),
            wm_disk,
            wm_prefix.as_str(),
        ] {
            buf.extend_from_slice(&(part.len() as u64).to_be_bytes());
            buf.extend_from_slice(part.as_bytes());
        }
        Ok(format!("ns-{:016x}", xxh3_64(&buf)))
    }
}

fn extract_base_path(base_url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(base_url) {
        return parsed.path().trim_matches('/').to_owned();
    }
    if let Some(rest) = base_url.strip_prefix("//")
        && let Ok(parsed) = url::Url::parse(&format!("http://{rest}"))
    {
        return parsed.path().trim_matches('/').to_owned();
    }
    base_url.trim_matches('/').to_owned()
}
