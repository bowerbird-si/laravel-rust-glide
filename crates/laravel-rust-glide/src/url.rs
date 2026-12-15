//! Signed Glide URL helper for templates, controllers, and services.

use laravel_rust_glide_core::{GlideError, Params, UrlBuilder};

use crate::config::GlideConfig;

/// Signed URL generator configured from [`GlideConfig`].
///
/// Resolved from the container via [`crate::configured_url`] or constructed with
/// [`GlideUrl::from_config`].
#[derive(Clone, Debug)]
pub struct GlideUrl {
    builder: UrlBuilder,
}

impl GlideUrl {
    /// Creates a [`GlideUrl`] helper from [`GlideConfig`].
    pub fn from_config(config: &GlideConfig) -> Result<Self, GlideError> {
        Ok(Self {
            builder: config.url_builder()?,
        })
    }

    /// Creates a [`GlideUrl`] directly from a [`UrlBuilder`].
    #[must_use]
    pub const fn new(builder: UrlBuilder) -> Self {
        Self { builder }
    }

    /// Generates a signed (when a signing key is configured) image URL for `path` and `params`.
    pub fn url(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        self.builder.get_url(path, params)
    }

    /// Generates a signed image URL selecting one or more comma-separated presets (`p`).
    pub fn preset(&self, path: &str, preset: &str) -> Result<String, GlideError> {
        let mut params = Params::new();
        params.insert("p".to_owned(), preset.to_owned());
        self.builder.get_url(path, &params)
    }
}

/// Convenience URL helper building a Glide URL from `config`, `path`, and `params`.
pub fn glide_url(config: &GlideConfig, path: &str, params: &Params) -> Result<String, GlideError> {
    GlideUrl::from_config(config)?.url(path, params)
}
