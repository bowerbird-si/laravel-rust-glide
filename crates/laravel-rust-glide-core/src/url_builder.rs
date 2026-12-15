//! Signed and unsigned Glide URL builder corresponding to PHP `League\Glide\Urls\UrlBuilder`.

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use url::Url;

use crate::error::GlideError;
use crate::params::{Params, php_http_build_query};
use crate::path::sanitize_relative_path;
use crate::signature::{Signature, SignatureAlgorithm, SignatureFactory};

// RFC 3986 path segment encoding set: encodes controls, spaces, quotes, `#`, `?`, `%`, `/`, `<`,
// `>`, `` ` ``, `{`, `}`, and `\` so validated filename segments stay strictly path data.
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'\\')
    .add(b'`')
    .add(b'{')
    .add(b'}');

/// Builds Glide image URLs, optionally appending a URL signature (`s`).
///
/// Corresponds to PHP `League\Glide\Urls\UrlBuilder`. Validates decoded path segments before URL
/// assembly and percent-encodes each segment as path data so untrusted filenames cannot inject
/// dot segments, query parameters, or fragments into the signed path.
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
    /// Rejects path traversal (raw or percent-encoded), `?`/`#` delimiters in `path`, and malformed
    /// base URLs (such as `":80"`). Each validated segment is percent-encoded consistently for both
    /// absolute and relative base URLs, and when a [`Signature`] is configured the exact encoded
    /// URL path is signed.
    pub fn get_url(&self, path: &str, params: &Params) -> Result<String, GlideError> {
        let (origin_prefix, url_path) = build_safe_url_parts(&self.base_url, self.is_relative_domain, path)?;

        let mut pairs: Vec<(String, String)> = params
            .iter()
            .filter(|(k, _)| self.signature.is_none() || k.as_str() != "s")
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

    /// Builds a Glide URL preserving the exact caller-supplied key order in the query string.
    ///
    /// Rejects duplicate `s` keys when signing and validates `path` identically to [`Self::get_url`].
    pub fn get_url_ordered<'a, I>(&self, path: &str, params: I) -> Result<String, GlideError>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let (origin_prefix, url_path) = build_safe_url_parts(&self.base_url, self.is_relative_domain, path)?;

        let mut ordered: Vec<(String, String)> = Vec::new();
        let mut sorted = Params::new();
        for (k, v) in params {
            sorted.insert(k.to_owned(), v.to_owned());
            if self.signature.is_some() && k == "s" {
                continue;
            }
            if let Some(existing) = ordered.iter_mut().find(|(ek, _)| ek == k) {
                existing.1 = v.to_owned();
            } else {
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

fn sanitize_and_encode_url_path(path: &str) -> Result<String, GlideError> {
    if path.starts_with("//") || path.ends_with("//") {
        return Err(GlideError::InvalidPath(
            "double slash not allowed in path".to_owned(),
        ));
    }
    if path.contains('?') || path.contains('#') {
        return Err(GlideError::InvalidPath(
            "query or fragment delimiter not allowed in path".to_owned(),
        ));
    }
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);

    // Validate both raw and percent-decoded segments so `%2e%2e`, `%2f`, `%3f`, `%23`, `%5c`, or
    // `%00` cannot alter the normalized URL path after concatenation.
    let decoded = sanitize_relative_path(trimmed, true)?;
    if decoded.contains('?') || decoded.contains('#') {
        return Err(GlideError::InvalidPath(
            "encoded query or fragment delimiter not allowed in path".to_owned(),
        ));
    }

    let encoded_segments: Vec<String> = decoded
        .split('/')
        .map(|seg| utf8_percent_encode(seg, PATH_SEGMENT_ENCODE_SET).to_string())
        .collect();
    Ok(encoded_segments.join("/"))
}

fn build_safe_url_parts(
    base_url: &str,
    is_relative_domain: bool,
    path: &str,
) -> Result<(String, String), GlideError> {
    let encoded_rel = sanitize_and_encode_url_path(path)?;

    if base_url.is_empty() {
        return Ok((String::new(), format!("/{encoded_rel}")));
    }

    if base_url.starts_with(':') {
        return Err(GlideError::InvalidBaseUrl);
    }

    if base_url.contains("://") {
        let parsed = Url::parse(base_url).map_err(|_| GlideError::InvalidBaseUrl)?;
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(GlideError::InvalidBaseUrl);
        }
        let host = parsed.host_str().ok_or(GlideError::InvalidBaseUrl)?;
        let mut origin = if is_relative_domain {
            format!("//{host}")
        } else {
            format!("{}://{host}", parsed.scheme())
        };
        if let Some(port) = parsed.port() {
            origin.push_str(&format!(":{port}"));
        }
        let base_path = parsed.path().trim_matches('/');
        let url_path = if base_path.is_empty() {
            format!("/{encoded_rel}")
        } else {
            format!("/{base_path}/{encoded_rel}")
        };
        return Ok((origin, url_path));
    }

    // Relative base path (for example `"/img"` or `"img"`).
    if base_url.contains('?') || base_url.contains('#') {
        return Err(GlideError::InvalidBaseUrl);
    }
    let clean_base = sanitize_relative_path(base_url.trim_matches('/'), false)?;
    Ok((String::new(), format!("/{clean_base}/{encoded_rel}")))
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
