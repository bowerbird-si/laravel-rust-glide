//! Security tests for constant-time HMAC verification, path traversal rejection,
//! pre-decode pixel bomb caps, watermark disk confinement, and symlink escape protection.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel_rust_glide_core::{
    Api, GlideError, LocalStorage, MemoryStorage, Params, SecurityLimits, Server, ServerConfig,
    ServerFactory, Signature, SignatureFactory, Storage as _, UrlBuilderFactory, params_from,
    resolve_source_path, resolve_watermark_path, validate_cache_path,
};
use laravel_rust_image_core::Image;

#[test]
fn hmac_signature_default_signs_and_verifies_in_constant_time() {
    let sig = SignatureFactory::create("super-secret-signing-key").expect("sig");
    let params = params_from([("w", "300"), ("fm", "webp")]);
    let signed = sig.add_signature("photos/cat.jpg", &params);

    // HMAC-SHA256 hex digest is 64 lowercase hex characters.
    let token = signed.get("s").expect("token");
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));

    sig.validate_request("photos/cat.jpg", &signed).expect("valid");
    sig.validate_request("/photos/cat.jpg", &signed)
        .expect("leading slash valid");

    // Tampered parameter fails.
    let mut tampered = signed.clone();
    tampered.insert("w".to_owned(), "301".to_owned());
    assert!(matches!(
        sig.validate_request("photos/cat.jpg", &tampered),
        Err(GlideError::InvalidSignature)
    ));

    // Tampered path fails.
    assert!(matches!(
        sig.validate_request("photos/dog.jpg", &signed),
        Err(GlideError::InvalidSignature)
    ));

    // Missing signature fails.
    assert!(matches!(
        sig.validate_request("photos/cat.jpg", &params),
        Err(GlideError::MissingSignature)
    ));
}

#[test]
fn signature_rejects_empty_key_and_redacts_debug() {
    assert!(matches!(Signature::new(""), Err(GlideError::InvalidConfig(_))));
    assert!(matches!(
        Signature::legacy_md5(""),
        Err(GlideError::InvalidConfig(_))
    ));
    let sig = Signature::new("my-top-secret-key").expect("sig");
    let debug = format!("{sig:?}");
    assert!(!debug.contains("my-top-secret-key"));
    assert!(debug.contains("[REDACTED]"));
}

#[test]
fn server_verifies_signature_before_touching_storage_or_decoding() {
    let source = MemoryStorage::new();
    // Source intentionally has corrupt bytes and missing files — invalid signature must fail FIRST.
    source
        .insert("secret.png", b"not-a-valid-image".to_vec())
        .expect("insert");
    let mut cfg = ServerConfig::default();
    cfg.signature = Some(Signature::new("strict-key").expect("sig"));
    let server = Server::new(source, MemoryStorage::new(), cfg);

    // Missing signature on a missing file must return MissingSignature, not FileNotFound.
    let err = server
        .make_image("nonexistent.png", &Params::new())
        .expect_err("must reject unsigned");
    assert!(matches!(err, GlideError::MissingSignature));

    // Bad signature on corrupt file must return InvalidSignature, not decode error.
    let bad = params_from([(
        "s",
        "0000000000000000000000000000000000000000000000000000000000000000",
    )]);
    let err = server
        .make_image("secret.png", &bad)
        .expect_err("must reject bad sig");
    assert!(matches!(err, GlideError::InvalidSignature));

    // Also verifies URL builder + server round-trip with HMAC-SHA256.
    let builder = UrlBuilderFactory::create("https://example.test/img", Some("strict-key")).expect("builder");
    let url = builder
        .get_url("photo.png", &params_from([("w", "50")]))
        .expect("url");
    assert!(url.starts_with("https://example.test/img/photo.png?w=50&s="));
}

#[test]
fn rejects_path_traversal_and_absolute_paths_everywhere() {
    let malicious = [
        "../secret.png",
        "a/../../secret.png",
        "a/./b.png",
        "..",
        ".",
        "%2e%2e/secret.png",
        "dir/%2e%2e%2fsecret.png",
        "%2fetc/passwd",
        "//etc/passwd",
        "dir//file.png",
        "dir\\secret.png",
        "dir%5csecret.png",
        "file:///etc/passwd",
        "C:/Windows/win.ini",
        "image.png\0.jpg",
        "image%00.png",
        "bad\nname.png",
    ];

    for payload in malicious {
        assert!(
            resolve_source_path(payload, "", "").is_err(),
            "resolve_source_path accepted malicious payload: {payload:?}"
        );
        assert!(
            resolve_watermark_path(payload, "").is_err(),
            "resolve_watermark_path accepted malicious payload: {payload:?}"
        );
        assert!(
            validate_cache_path(payload).is_err(),
            "validate_cache_path accepted malicious payload: {payload:?}"
        );
    }

    // Watermark and cache paths also reject single leading slash.
    assert!(resolve_watermark_path("/etc/passwd", "").is_err());
    assert!(validate_cache_path("/etc/passwd").is_err());

    // Custom cache path resolver output is also validated against traversal.
    let mut cfg = ServerConfig::default();
    cfg.cache_path_resolver = Some(Arc::new(|_, _| Ok("../../escape.png".to_owned())));
    assert!(matches!(
        cfg.resolve_cache_path("ok.png", &Params::new()),
        Err(GlideError::InvalidPath(_))
    ));
}

#[test]
fn pre_decode_caps_block_pixel_bombs_and_oversized_params() {
    let api = Api::default();
    // Corrupt bytes: pre_check_params must reject BEFORE attempting to decode.
    let dummy_bytes = b"not-even-an-image";

    // Width bomb (w=10000 > 4096)
    let err = api
        .run(dummy_bytes, &params_from([("w", "10000")]))
        .expect_err("width bomb");
    assert!(matches!(err, GlideError::LimitExceeded(_)));

    // DPR multiplied width bomb (w=2000, dpr=4 -> 8000 > 4096)
    let err = api
        .run(dummy_bytes, &params_from([("w", "2000"), ("dpr", "4")]))
        .expect_err("dpr bomb");
    assert!(matches!(err, GlideError::LimitExceeded(_)));

    // Watermark size bomb (markw=5000 > 2048)
    let err = api
        .run(dummy_bytes, &params_from([("markw", "5000")]))
        .expect_err("watermark size bomb");
    assert!(matches!(err, GlideError::LimitExceeded(_)));

    // Border width bomb (border=2000,ff0000,expand > 1024)
    let err = api
        .run(dummy_bytes, &params_from([("border", "2000,ff0000,expand")]))
        .expect_err("border bomb");
    assert!(matches!(err, GlideError::LimitExceeded(_)));

    // Parameter count bomb (> 64 params)
    let mut many = BTreeMap::new();
    for i in 0..70 {
        many.insert(format!("k{i}"), "1".to_owned());
    }
    let err = api.run(dummy_bytes, &many).expect_err("param count bomb");
    assert!(matches!(err, GlideError::LimitExceeded(_)));

    // Focal zoom bomb (> max_zoom=10.0) on a real tiny image
    let tiny = Image::create(20, 20).expect("img").to_png().expect("png");
    let err = api
        .run(
            tiny.to_bytes(),
            &params_from([("w", "20"), ("h", "20"), ("fit", "crop-50-50-50")]),
        )
        .expect_err("zoom bomb");
    assert!(matches!(err, GlideError::LimitExceeded(_)));

    // Unsupported formats rejected before decoding.
    for fmt in ["tiff", "heic", "jxl"] {
        let err = api
            .run(dummy_bytes, &params_from([("fm", fmt)]))
            .expect_err("unsupported format");
        assert!(matches!(err, GlideError::UnsupportedFormat(_)));
    }
}

#[test]
fn blur_is_capped_by_security_limits() {
    let mut limits = SecurityLimits::default();
    limits.max_blur = 4;
    let api = Api::new(limits);
    let tiny = Image::create(16, 16).expect("img").to_png().expect("png");
    // blur=100 is capped to 4 passes and finishes promptly without panicking.
    let out = api
        .run(tiny.to_bytes(), &params_from([("blur", "100"), ("fm", "png")]))
        .expect("capped blur succeeds");
    assert_eq!(out.media_type(), "image/png");
}

#[test]
fn watermarks_are_confined_to_watermarks_storage() {
    let source = MemoryStorage::new();
    let cache = MemoryStorage::new();
    let watermarks = MemoryStorage::new();
    let img = Image::create(20, 20).expect("img").to_png().expect("png");
    source.insert("photo.png", img.to_bytes().to_vec()).expect("src");
    // Put a file in source disk only — watermark lookup must NOT read source disk, and traversal must fail.
    let server = Server::with_watermarks(source, cache, watermarks, ServerConfig::default());
    let err = server
        .make_image("photo.png", &params_from([("mark", "../source/photo.png")]))
        .expect_err("watermark traversal rejected");
    assert!(matches!(err, GlideError::InvalidPath(_)));
}

#[cfg(unix)]
#[test]
fn local_storage_blocks_symlink_escape_outside_root() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("outer");
    let root = outer.path().join("source");
    let cache_dir = outer.path().join("cache");
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::create_dir_all(&cache_dir).expect("mkdir");

    let secret = outer.path().join("secret.png");
    let png = Image::create(8, 8).expect("img").to_png().expect("png");
    std::fs::write(&secret, png.to_bytes()).expect("write secret");
    symlink(&secret, root.join("escape.png")).expect("symlink");

    let storage = LocalStorage::new(&root).expect("storage");
    let err = storage
        .read_bounded("escape.png", 1024 * 1024)
        .expect_err("must block symlink escape");
    assert!(matches!(err, GlideError::InvalidPath(_)));

    let server = ServerFactory::create_local(&root, &cache_dir, ServerConfig::default()).expect("server");
    let err = server
        .make_image("escape.png", &Params::new())
        .expect_err("server must block symlink escape");
    assert!(matches!(err, GlideError::InvalidPath(_)));
}
