//! Manipulation parameter maps, bounded query parsing, and PHP-compatible `http_build_query` serialization.

use std::collections::BTreeMap;

use crate::error::GlideError;
use crate::limits::SecurityLimits;

/// Ordered map of Glide manipulation query parameters (`k -> v`).
///
/// Uses `BTreeMap` so serialization and hashing are deterministic across runs.
pub type Params = BTreeMap<String, String>;

/// Parses a raw URL query string into a [`Params`] map while enforcing [`SecurityLimits`].
///
/// Bounds the raw query string byte length (`max_query_bytes`), counts every wire-level pair
/// (including duplicates) against `max_params`, enforces `max_param_value_bytes` per field, and
/// rejects duplicate `s` (signature) fields with [`GlideError::InvalidSignature`].
pub fn parse_query_string(raw_query: Option<&str>, limits: &SecurityLimits) -> Result<Params, GlideError> {
    let mut params = Params::new();
    let Some(query) = raw_query else {
        return Ok(params);
    };
    if query.is_empty() {
        return Ok(params);
    }
    if query.len() > limits.max_query_bytes {
        return Err(GlideError::LimitExceeded(format!(
            "query string length {} exceeds maximum {} bytes",
            query.len(),
            limits.max_query_bytes
        )));
    }

    let mut pair_count = 0usize;
    let mut seen_signature = false;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        pair_count += 1;
        if pair_count > limits.max_params {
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
        if key.as_ref() == "s" {
            if seen_signature {
                return Err(GlideError::InvalidSignature);
            }
            seen_signature = true;
        }
        params.insert(key.into_owned(), value.into_owned());
    }
    Ok(params)
}

/// Encodes a single query component using PHP's default `PHP_QUERY_RFC1738` (`urlencode`) rules.
///
/// Unreserved characters are ASCII alphanumerics plus `-`, `_`, and `.`. Spaces encode as `+`.
/// Every other byte (including `~` and `*`) is percent-encoded with uppercase hex digits.
#[must_use]
pub fn php_urlencode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            b => {
                out.push('%');
                out.push(char::from(HEX[usize::from(b >> 4)]));
                out.push(char::from(HEX[usize::from(b & 0x0F)]));
            }
        }
    }
    out
}

/// Serializes sorted `(key, value)` pairs identically to PHP `http_build_query($params)`.
#[must_use]
pub fn php_http_build_query<'a, I>(pairs: I) -> String
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut out = String::new();
    for (idx, (key, value)) in pairs.into_iter().enumerate() {
        if idx > 0 {
            out.push('&');
        }
        out.push_str(&php_urlencode(key));
        out.push('=');
        out.push_str(&php_urlencode(value));
    }
    out
}

/// Serializes a sorted [`Params`] map using [`php_http_build_query`].
#[must_use]
pub fn build_sorted_query(params: &Params) -> String {
    php_http_build_query(params.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

/// Builds a [`Params`] map from any iterator of string-like key/value pairs.
#[must_use]
pub fn params_from<I, K, V>(iter: I) -> Params
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    iter.into_iter().map(|(k, v)| (k.into(), v.into())).collect()
}

/// Parses a PHP-compatible `is_numeric` decimal string (optional leading whitespace, optional sign,
/// integer or decimal digits, optional exponent).
pub(crate) fn parse_php_numeric(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val = trimmed.parse::<f64>().ok()?;
    if val.is_finite() { Some(val) } else { None }
}
