//! Signed and unsigned Glide URL builder corresponding to PHP `League\Glide\Urls\UrlBuilder`.

use url::Url;

use crate::error::GlideError;
use crate::params::{Params, php_http_build_query};
use crate::path::sanitize_relative_path;
use crate::signature::{Signature, SignatureAlgorithm, SignatureFactory};

/// Builds Glide image URLs, optionally appending a URL signature (`s`).
///
/// Corresponds to PHP `League\Glide\Urls\UrlBuilder`.
#[derive(Clone, Debug)]
pub struct UrlBuilder {
    base_url: String,
    is_relative_domain: bool,
    signature: Option<Signature>,
}

impl Default for UrlBuilder {
    fn default() -> Self {
        Self::new("", None)
    }
}

impl UrlBuilder {
    /// Creates a URL builder with the given base URL and optional [`Signature`].
    #[must_use]
    pub fn new(base_url: impl AsRef<str>, signature: Option<Signature>) -> Self {
        let mut builder = Self {
            base_url: String::new(),
            is_relative_domain: false,
            signature,
        };
        builder.set_base_url(base_url);
        builder
    }

    /// Updates the base URL (`UrlBuilder::setBaseUrl`).
    pub fn set_base_url(&mut self, base_url: impl AsRef<str>) {
        let raw = base_url.as_ref();
        if let Some(rest) = raw.strip_prefix("//") {
            self.base_url = format!("http://{rest}").trim_end_matches('/').to_owned();
            self.is_relative_domain = true;
        } else {
            self.base_url = raw.trim_end_matches('/').to_owned();
            self.is_relative_domain = false;
        }
    }

    /// Updates the optional [`Signature`] (`UrlBuilder::setSignature`).
    pub fn set_signature(&mut self, signature: Option<Signature>) {
        self.signature = signature;
    }

    /// Builds a Glide URL for `path` and manipulation `params` (`UrlBuilder::getUrl`).
    ///
    /// Rejects path traversal in `path` and malformed base URLs (such as `":80"`).
    /// When a [`Signature`] is configured, signs the full URL path (including any base URL path
    /// prefix) and appends `s=<signature>` at the end of the query string.
    pub fn get_url(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        let clean_rel = sanitize_url_path(path)?;
        let combined = if self.base_url.is_empty() {
            format!("/{clean_rel}")
        } else {
            format!("{}/{clean_rel}", self.base_url)
        };

        let (origin_prefix, url_path) = parse_base_and_path(&combined, self.is_relative_domain)?;

        // Preserve param order while placing `s` last when signed, matching PHP `array_merge($params, ['s' => ...])`.
        let mut pairs: Vec<(String, String)> = params
            .iter()
            .filter(|(k, _)| k.as_str() != "s")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if let Some(sig) = &self.signature {
            let token = sig.generate_signature(&url_path, params);
            pairs.push(("s".to_owned(), token));
        }

        let mut url = format!("{origin_prefix}{url_path}");
        if !pairs.is_empty() {
            let qs = php_http_build_query(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            url.push('?');
            url.push_str(&qs);
        }

        Ok(url)
    }
}

/// Builds URLs from parameter slices preserving caller-supplied query order, matching PHP
/// associative array ordering when signing and encoding.
impl UrlBuilder {
    /// Builds a Glide URL preserving the exact caller-supplied key order in the query string.
    pub fn get_url_ordered<'a, I>(&self, path: &str, params: I) -> Result<String, GlideError>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let clean_rel = sanitize_url_path(path)?;
        let combined = if self.base_url.is_empty() {
            format!("/{clean_rel}")
        } else {
            format!("{}/{clean_rel}", self.base_url)
        };

        let (origin_prefix, url_path) = parse_base_and_path(&combined, self.is_relative_domain)?;

        let mut ordered: Vec<(String, String)> = Vec::new();
        let mut sorted = Params::new();
        for (k, v) in params {
            sorted.insert(k.to_owned(), v.to_owned());
            if k != "s" {
                ordered.push((k.to_owned(), v.to_owned()));
            }
        }

        if let Some(sig) = &self.signature {
            let token = sig.generate_signature(&url_path, &sorted);
            ordered.push(("s".to_owned(), token));
        }

        let mut url = format!("{origin_prefix}{url_path}");
        if !ordered.is_empty() {
            let qs = php_http_build_query(ordered.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            url.push('?');
            url.push_str(&qs);
        }

        Ok(url)
    }
}

fn sanitize_url_path(path: &str) -> Result<String, GlideError> {
    if path.starts_with("//") || path.ends_with("//") {
        return Err(GlideError::InvalidPath(
            "double slash not allowed in path".to_owned(),
        ));
    }
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    sanitize_relative_path(trimmed, false)
}

fn parse_base_and_path(combined: &str, is_relative_domain: bool) -> Result<(String, String), GlideError> {
    // Reject malformed URLs starting with `:` (e.g. `:80/image.jpg`, matching PHP `parse_url` returning false).
    if combined.starts_with(':') {
        return Err(GlideError::InvalidBaseUrl);
    }

    if combined.contains("://") {
        let parsed = Url::parse(combined).map_err(|_| GlideError::InvalidBaseUrl)?;
        let host = parsed.host_str().ok_or(GlideError::InvalidBaseUrl)?;
        let mut origin = if is_relative_domain {
            format!("//{host}")
        } else {
            format!("{}://{host}", parsed.scheme())
        };
        if let Some(port) = parsed.port() {
            origin.push_str(&format!(":{port}"));
        }
        let clean_path = format!("/{}", parsed.path().trim_matches('/'));
        return Ok((origin, clean_path));
    }

    // Relative path without host.
    let clean_path = format!("/{}", combined.trim_matches('/'));
    Ok((String::new(), clean_path))
}

/// Factory corresponding to PHP `League\Glide\Urls\UrlBuilderFactory`.
#[derive(Clone, Copy, Debug)]
pub struct UrlBuilderFactory;

impl UrlBuilderFactory {
    /// Creates a [`UrlBuilder`], optionally signed with HMAC-SHA256 (`UrlBuilderFactory::create`).
    pub fn create(base_url: impl AsRef<str>, sign_key: Option<&str>) -> Result<UrlBuilder, GlideError> {
        Self::create_with_algorithm(base_url, sign_key, SignatureAlgorithm::HmacSha256)
    }

    /// Creates a [`UrlBuilder`] using an explicit [`SignatureAlgorithm`].
    pub fn create_with_algorithm(
        base_url: impl AsRef<str>,
        sign_key: Option<&str>,
        algorithm: SignatureAlgorithm,
    ) -> Result<UrlBuilder, GlideError> {
        let signature = match sign_key {
            Some(key) => Some(match algorithm {
                SignatureAlgorithm::HmacSha256 => SignatureFactory::create(key)?,
                SignatureAlgorithm::LegacyMd5 => SignatureFactory::create_legacy_md5(key)?,
            }),
            None => None,
        };
        Ok(UrlBuilder::new(base_url, signature))
    }
}
