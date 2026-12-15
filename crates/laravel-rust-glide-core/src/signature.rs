//! Constant-time URL signing and verification corresponding to PHP `League\Glide\Signatures\Signature`.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest as _, Md5};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::error::GlideError;
use crate::params::{Params, build_sorted_query};

type HmacSha256 = Hmac<Sha256>;

/// Cryptographic algorithm used by [`Signature`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum SignatureAlgorithm {
    /// HMAC-SHA256 over `ltrim(path, '/') + "?" + sorted_query`, encoded as 64 lowercase hex chars.
    ///
    /// Default algorithm for new signatures.
    #[default]
    HmacSha256,
    /// Legacy Glide 4.x MD5 format (`md5(sign_key + ":" + ltrim(path, '/') + "?" + sorted_query)`).
    ///
    /// Provided strictly as an opt-in compatibility mode for verifying existing PHP Glide URLs.
    /// Always verified in constant time.
    LegacyMd5,
}

/// Generates and validates signed Glide image URLs in constant time.
///
/// Corresponds to PHP `League\Glide\Signatures\Signature`. Uses HMAC-SHA256 by default; use
/// [`Signature::legacy_md5`] when interoperability with existing PHP `league/glide` signed URLs is
/// required.
#[derive(Clone)]
pub struct Signature {
    sign_key: String,
    algorithm: SignatureAlgorithm,
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signature")
            .field("sign_key", &"[REDACTED]")
            .field("algorithm", &self.algorithm)
            .finish()
    }
}

impl Signature {
    /// Creates a new HMAC-SHA256 signer with the given secret key.
    ///
    /// Rejects empty keys with [`GlideError::InvalidConfig`].
    pub fn new(sign_key: impl Into<String>) -> Result<Self, GlideError> {
        Self::with_algorithm(sign_key, SignatureAlgorithm::HmacSha256)
    }

    /// Creates a legacy Glide 4.x MD5-compatible signer with constant-time verification.
    ///
    /// Rejects empty keys with [`GlideError::InvalidConfig`].
    pub fn legacy_md5(sign_key: impl Into<String>) -> Result<Self, GlideError> {
        Self::with_algorithm(sign_key, SignatureAlgorithm::LegacyMd5)
    }

    /// Creates a signer with an explicit [`SignatureAlgorithm`].
    pub fn with_algorithm(
        sign_key: impl Into<String>,
        algorithm: SignatureAlgorithm,
    ) -> Result<Self, GlideError> {
        let sign_key = sign_key.into();
        if sign_key.is_empty() {
            return Err(GlideError::InvalidConfig(
                "signing key must not be empty".to_owned(),
            ));
        }
        Ok(Self { sign_key, algorithm })
    }

    /// Returns the active [`SignatureAlgorithm`].
    #[must_use]
    pub const fn algorithm(&self) -> SignatureAlgorithm {
        self.algorithm
    }

    /// Computes the signature token for `path` and `params`, matching PHP `Signature::generateSignature`.
    ///
    /// Any existing `s` entry in `params` is ignored, parameters are sorted by key, and leading `/`
    /// characters are stripped from `path` before signing.
    #[must_use]
    pub fn generate_signature(&self, path: &str, params: &Params) -> String {
        let mut filtered = params.clone();
        filtered.remove("s");
        let query = build_sorted_query(&filtered);
        let canonical = format!("{}?{query}", path.trim_start_matches('/'));

        match self.algorithm {
            SignatureAlgorithm::HmacSha256 => {
                // HMAC-SHA256 accepts keys of any length; new_from_slice cannot fail for Hmac<Sha256>.
                let Ok(mut mac) = HmacSha256::new_from_slice(self.sign_key.as_bytes()) else {
                    return String::new();
                };
                mac.update(canonical.as_bytes());
                encode_hex(&mac.finalize().into_bytes())
            }
            SignatureAlgorithm::LegacyMd5 => {
                let mut hasher = Md5::new();
                hasher.update(self.sign_key.as_bytes());
                hasher.update(b":");
                hasher.update(canonical.as_bytes());
                encode_hex(&hasher.finalize())
            }
        }
    }

    /// Returns a copy of `params` with `"s"` set to the generated signature (`Signature::addSignature`).
    #[must_use]
    pub fn add_signature(&self, path: &str, params: &Params) -> Params {
        let sig = self.generate_signature(path, params);
        let mut out = params.clone();
        out.insert("s".to_owned(), sig);
        out
    }

    /// Validates `params["s"]` against the expected signature in constant time (`Signature::validateRequest`).
    ///
    /// Returns [`GlideError::MissingSignature`] when `"s"` is absent and
    /// [`GlideError::InvalidSignature`] when the token does not match.
    pub fn validate_request(&self, path: &str, params: &Params) -> Result<(), GlideError> {
        let Some(provided) = params.get("s") else {
            return Err(GlideError::MissingSignature);
        };
        let expected = self.generate_signature(path, params);
        if provided.as_bytes().ct_eq(expected.as_bytes()).into() {
            Ok(())
        } else {
            Err(GlideError::InvalidSignature)
        }
    }
}

/// Factory corresponding to PHP `League\Glide\Signatures\SignatureFactory`.
#[derive(Clone, Copy, Debug)]
pub struct SignatureFactory;

impl SignatureFactory {
    /// Creates an HMAC-SHA256 [`Signature`] instance (`SignatureFactory::create`).
    pub fn create(sign_key: impl Into<String>) -> Result<Signature, GlideError> {
        Signature::new(sign_key)
    }

    /// Creates a legacy Glide 4.x MD5-compatible [`Signature`] instance.
    pub fn create_legacy_md5(sign_key: impl Into<String>) -> Result<Signature, GlideError> {
        Signature::legacy_md5(sign_key)
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0F)]));
    }
    out
}
