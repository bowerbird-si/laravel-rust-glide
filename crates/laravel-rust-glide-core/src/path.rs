//! Security-hardened relative path normalization and containment for source, cache, and watermark paths.

use percent_encoding::percent_decode_str;

use crate::error::GlideError;

/// Validates and normalizes an untrusted relative path, rejecting traversal, absolute paths,
/// backslashes, control characters, null bytes, and scheme identifiers.
///
/// Both the raw input and the percent-decoded path are checked when `decode_percent` is `true`, so
/// encoded traversal payloads such as `%2e%2e%2f` or `%2fetc%2fpasswd` are rejected cleanly.
pub fn sanitize_relative_path(raw: &str, decode_percent: bool) -> Result<String, GlideError> {
    check_raw_safety(raw)?;

    let decoded = if decode_percent {
        percent_decode_str(raw)
            .decode_utf8()
            .map_err(|_| GlideError::InvalidPath("invalid UTF-8 percent-encoding".to_owned()))?
            .into_owned()
    } else {
        raw.to_owned()
    };

    check_decoded_safety(&decoded)?;

    let trimmed = decoded.trim_matches('/');
    if trimmed.is_empty() {
        return Err(GlideError::MissingPath);
    }

    let mut segments = Vec::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(GlideError::InvalidPath(
                "path contains empty or traversal segments".to_owned(),
            ));
        }
        segments.push(segment);
    }

    Ok(segments.join("/"))
}

/// Validates a path prefix (`source_path_prefix`, `cache_path_prefix`, `watermarks_path_prefix`).
///
/// Empty prefixes are allowed and return an empty string.
pub fn sanitize_prefix(prefix: &str) -> Result<String, GlideError> {
    let trimmed = prefix.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    sanitize_relative_path(trimmed, false)
}

/// Resolves a Glide source path from a request path, `base_url`, and `source_path_prefix`.
///
/// Mirrors PHP `Server::getSourcePath()` (trim `/`, strip `base_url/`, percent-decode, prepend
/// `source_path_prefix`) while rejecting path traversal, backslashes, null bytes, scheme prefixes,
/// and absolute paths (including encoded variants).
pub fn resolve_source_path(
    path: &str,
    base_url: &str,
    source_path_prefix: &str,
) -> Result<String, GlideError> {
    check_raw_safety(path)?;

    let mut candidate = path.trim_matches('/');
    let trimmed_base = base_url.trim_matches('/');
    if !trimmed_base.is_empty() {
        let with_slash = format!("{trimmed_base}/");
        if let Some(rest) = candidate.strip_prefix(&with_slash) {
            candidate = rest.trim_matches('/');
        }
    }

    if candidate.is_empty() {
        return Err(GlideError::MissingPath);
    }

    // Check raw segments before decoding so `%2f` or `..` before stripping cannot smuggle traversal.
    validate_raw_segments(candidate)?;

    let decoded = percent_decode_str(candidate)
        .decode_utf8()
        .map_err(|_| GlideError::InvalidPath("invalid UTF-8 percent-encoding".to_owned()))?;
    check_decoded_safety(&decoded)?;

    let clean = normalize_strict_segments(decoded.trim_matches('/'))?;
    let prefix = sanitize_prefix(source_path_prefix)?;
    if prefix.is_empty() {
        Ok(clean)
    } else {
        Ok(format!("{prefix}/{clean}"))
    }
}

/// Resolves a watermark path inside the configured watermarks disk and prefix.
///
/// Rejects absolute paths, traversal segments, backslashes, and schemes.
pub fn resolve_watermark_path(mark: &str, watermarks_path_prefix: &str) -> Result<String, GlideError> {
    if mark.starts_with('/') {
        return Err(GlideError::InvalidPath(
            "watermark path must be relative".to_owned(),
        ));
    }
    let clean = sanitize_relative_path(mark, true)?;
    let prefix = sanitize_prefix(watermarks_path_prefix)?;
    if prefix.is_empty() {
        Ok(clean)
    } else {
        Ok(format!("{prefix}/{clean}"))
    }
}

/// Validates a generated or custom-resolved cache path to guarantee disk containment.
pub fn validate_cache_path(path: &str) -> Result<String, GlideError> {
    if path.starts_with('/') {
        return Err(GlideError::InvalidPath("cache path must be relative".to_owned()));
    }
    // Validate both raw and percent-decoded forms so encoded traversal cannot sneak through a
    // custom cache path resolver.
    let _ = sanitize_relative_path(path, true)?;
    sanitize_relative_path(path, false)
}

fn check_raw_safety(raw: &str) -> Result<(), GlideError> {
    if raw.contains('\0') {
        return Err(GlideError::InvalidPath("null byte in path".to_owned()));
    }
    if raw.contains('\\') {
        return Err(GlideError::InvalidPath("backslash in path".to_owned()));
    }
    if raw.contains("://") {
        return Err(GlideError::InvalidPath("scheme not allowed in path".to_owned()));
    }
    if raw.contains("//") {
        return Err(GlideError::InvalidPath(
            "double slash not allowed in path".to_owned(),
        ));
    }
    if raw.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(GlideError::InvalidPath("control character in path".to_owned()));
    }
    // Reject Windows drive letter prefixes like `C:` or `C:/...`.
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(GlideError::InvalidPath(
            "drive prefix not allowed in path".to_owned(),
        ));
    }
    Ok(())
}

fn check_decoded_safety(decoded: &str) -> Result<(), GlideError> {
    check_raw_safety(decoded)?;
    // Reject leading slash after percent-decoding (e.g. `%2fetc/passwd`).
    if decoded.starts_with('/') {
        return Err(GlideError::InvalidPath("absolute path not allowed".to_owned()));
    }
    Ok(())
}

fn validate_raw_segments(raw: &str) -> Result<(), GlideError> {
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(GlideError::InvalidPath(
                "path contains empty or traversal segments".to_owned(),
            ));
        }
    }
    Ok(())
}

fn normalize_strict_segments(path: &str) -> Result<String, GlideError> {
    if path.is_empty() {
        return Err(GlideError::MissingPath);
    }
    let mut segments = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(GlideError::InvalidPath(
                "path contains empty or traversal segments".to_owned(),
            ));
        }
        segments.push(seg);
    }
    Ok(segments.join("/"))
}
