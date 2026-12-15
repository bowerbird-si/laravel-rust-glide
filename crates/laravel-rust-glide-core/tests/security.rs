//! Security tests for constant-time HMAC verification, path traversal rejection,
//! pre-decode pixel bomb caps, watermark disk confinement, and symlink escape protection.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel_rust_glide_core::{
    Api, FileMetadata, GlideError, LocalStorage, MemoryStorage, Params, SecurityLimits, Server, ServerConfig,
    ServerFactory, Signature, SignatureFactory, Storage as _, UrlBuilderFactory, params_from,
    parse_query_string, resolve_source_path, resolve_watermark_path, validate_cache_path,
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

#[test]
fn url_builder_rejects_encoded_traversal_and_delimiters_and_encodes_spaces() {
    let abs = UrlBuilderFactory::create("https://example.test/img", Some("tenant-key")).expect("abs");
    let rel = UrlBuilderFactory::create("/img", Some("tenant-key")).expect("rel");

    // Encoded dot segments, query, and fragment injection must be rejected before signing.
    for payload in [
        "tenant-a/%2e%2e/tenant-b/secret.png",
        "tenant-a/../secret.png",
        "tenant-a/photo.png?w=9999",
        "tenant-a/photo.png#frag",
        "tenant-a/%2fsecret.png",
    ] {
        assert!(
            matches!(
                abs.get_url(payload, &Params::new()),
                Err(GlideError::InvalidPath(_))
            ),
            "abs builder must reject {payload:?}"
        );
        assert!(
            matches!(
                rel.get_url(payload, &Params::new()),
                Err(GlideError::InvalidPath(_))
            ),
            "rel builder must reject {payload:?}"
        );
    }

    // Ordinary filenames with spaces must be percent-encoded consistently for both relative and
    // absolute base URLs and verify against the emitted encoded request path.
    let sig = Signature::new("tenant-key").expect("sig");
    let rel_url = rel
        .get_url("summer photo.jpg", &params_from([("w", "100")]))
        .expect("rel url");
    assert!(rel_url.starts_with("/img/summer%20photo.jpg?"));
    let (rel_path, rel_query) = rel_url.split_once('?').expect("query");
    let rel_params = parse_query_string(Some(rel_query), &SecurityLimits::default()).expect("parse");
    sig.validate_request(rel_path, &rel_params)
        .expect("relative signed space URL verifies");

    let abs_url = abs
        .get_url("summer photo.jpg", &params_from([("w", "100")]))
        .expect("abs url");
    assert!(abs_url.starts_with("https://example.test/img/summer%20photo.jpg?"));
    let parsed = url::Url::parse(&abs_url).expect("parse url");
    let abs_params = parse_query_string(parsed.query(), &SecurityLimits::default()).expect("parse");
    sig.validate_request(parsed.path(), &abs_params)
        .expect("absolute signed space URL verifies");
}

#[test]
fn cache_namespace_isolates_shared_cache_and_leaf_delete_preserves_siblings() {
    let source_a = MemoryStorage::new();
    let source_b = MemoryStorage::new();
    let shared_cache = MemoryStorage::new();

    let mut red = Image::create(12, 12).expect("img");
    red.fill(laravel_rust_image_core::Color::rgb(220, 20, 20));
    let mut blue = Image::create(12, 12).expect("img");
    blue.fill(laravel_rust_image_core::Color::rgb(20, 20, 220));

    source_a
        .insert("photos/avatar.png", red.to_png().expect("png").into_bytes())
        .expect("insert a");
    source_b
        .insert("photos/avatar.png", blue.to_png().expect("png").into_bytes())
        .expect("insert b");

    let mut cfg_a = ServerConfig::default();
    cfg_a.cache_namespace = Some("tenant-a".to_owned());
    let mut cfg_b = ServerConfig::default();
    cfg_b.cache_namespace = Some("tenant-b".to_owned());

    let server_a = Server::new(source_a, shared_cache.clone(), cfg_a);
    let server_b = Server::new(source_b, shared_cache.clone(), cfg_b);

    let params = params_from([("fm", "png")]);
    let resp_a = server_a
        .get_image_response("photos/avatar.png", &params)
        .expect("render a");
    let resp_b = server_b
        .get_image_response("photos/avatar.png", &params)
        .expect("render b");

    let img_a = Image::read(&resp_a.bytes).expect("decode a");
    let img_b = Image::read(&resp_b.bytes).expect("decode b");
    assert_eq!(img_a.pick_color(0, 0).expect("px").channels(), [220, 20, 20, 255]);
    assert_eq!(img_b.pick_color(0, 0).expect("px").channels(), [20, 20, 220, 255]);

    // Deleting cache for directory-like name "photos" must NOT wipe nested "photos/avatar.png".
    server_a.delete_cache("photos").expect("delete leaf");
    assert!(
        server_a
            .cache_file_exists("photos/avatar.png", &params)
            .expect("nested sibling preserved")
    );
    // Deleting tenant-a's avatar must NOT remove tenant-b's cached avatar.
    server_a
        .delete_cache("photos/avatar.png")
        .expect("delete tenant a");
    assert!(
        !server_a
            .cache_file_exists("photos/avatar.png", &params)
            .expect("a deleted")
    );
    assert!(
        server_b
            .cache_file_exists("photos/avatar.png", &params)
            .expect("b preserved")
    );

    // Custom cache_path_resolver must refuse delete_cache instead of guessing a parent folder.
    let mut custom_cfg = ServerConfig::default();
    custom_cfg.cache_path_resolver = Some(Arc::new(|path, _| Ok(format!("shared/{path}"))));
    let custom_server = Server::new(MemoryStorage::new(), shared_cache, custom_cfg);
    assert!(matches!(
        custom_server.delete_cache("photo.png"),
        Err(GlideError::CacheDeletionUnsupported)
    ));
}

#[test]
fn cache_extensions_output_budget_decimal_precheck_and_query_limits() {
    // 1. Optional cache extensions never emit active script/document extensions like .html or .js.
    let mut ext_cfg = ServerConfig::default();
    ext_cfg.cache_with_file_extensions = true;
    let html_cache = ext_cfg
        .resolve_cache_path("uploads/malicious.html", &Params::new())
        .expect("cache path");
    assert!(html_cache.ends_with(".jpg"), "got {html_cache}");
    let js_cache = ext_cfg
        .resolve_cache_path("uploads/payload.js", &Params::new())
        .expect("cache path");
    assert!(js_cache.ends_with(".jpg"), "got {js_cache}");

    // 2. Output byte cap rejects oversized encoded output BEFORE writing to cache.
    let source = MemoryStorage::new();
    let cache = MemoryStorage::new();
    let png = Image::create(64, 64).expect("img").to_png().expect("png");
    source.insert("big.png", png.into_bytes()).expect("insert");
    let mut out_cfg = ServerConfig::default();
    out_cfg.limits.max_output_bytes = 64;
    let server = Server::new(source, cache, out_cfg);
    let params = params_from([("fm", "png")]);
    assert!(matches!(
        server.make_image("big.png", &params),
        Err(GlideError::LimitExceeded(_))
    ));
    assert!(!server.cache_file_exists("big.png", &params).expect("not cached"));

    // 3. Decimal, scientific notation, and focal zoom bombs are rejected before decoding.
    let api = Api::default();
    for bad_params in [
        params_from([("w", "10000.5")]),
        params_from([("w", "1e5")]),
        params_from([("h", "9999.9")]),
        params_from([("fit", "crop-50-50-25")]),
    ] {
        assert!(
            matches!(
                api.run(b"not-an-image", &bad_params),
                Err(GlideError::LimitExceeded(_))
            ),
            "expected pre-decode LimitExceeded for {bad_params:?}"
        );
    }

    // 4. Asymmetric source header limits are rejected before pixel allocation.
    let mut asym_limits = SecurityLimits::default();
    asym_limits.max_width = 16;
    asym_limits.max_height = 128;
    let wide_png = Image::create(32, 8).expect("img").to_png().expect("png");
    assert!(matches!(
        Api::new(asym_limits).run(wide_png.to_bytes(), &Params::new()),
        Err(GlideError::LimitExceeded(_))
    ));

    // 5. Wire-level duplicate query pairs and duplicate `s` are rejected.
    let mut q_limits = SecurityLimits::default();
    q_limits.max_params = 4;
    assert!(matches!(
        parse_query_string(Some("a=1&a=2&a=3&a=4&a=5"), &q_limits),
        Err(GlideError::LimitExceeded(_))
    ));
    assert!(matches!(
        parse_query_string(Some("w=100&s=abc&s=def"), &SecurityLimits::default()),
        Err(GlideError::InvalidSignature)
    ));
    let mut small_q = SecurityLimits::default();
    small_q.max_query_bytes = 8;
    assert!(matches!(
        parse_query_string(Some("w=100&h=200"), &small_q),
        Err(GlideError::LimitExceeded(_))
    ));

    // 6. FileMetadata::new constructor works with #[non_exhaustive].
    let meta = FileMetadata::new(128, None);
    assert_eq!(meta.size, 128);
}

#[test]
fn round2_hardening_custom_resolver_namespace_relative_base_webp_and_default_metadata() {
    // 1. Custom cache_path_resolver still respects cache_namespace.
    let mut cfg_a = ServerConfig::default();
    cfg_a.cache_namespace = Some("tenant-a".to_owned());
    cfg_a.cache_path_resolver = Some(Arc::new(|path, _| Ok(format!("custom/{path}"))));
    let mut cfg_b = ServerConfig::default();
    cfg_b.cache_namespace = Some("tenant-b".to_owned());
    cfg_b.cache_path_resolver = Some(Arc::new(|path, _| Ok(format!("custom/{path}"))));
    let ka = cfg_a.resolve_cache_path("cat.png", &Params::new()).expect("ka");
    let kb = cfg_b.resolve_cache_path("cat.png", &Params::new()).expect("kb");
    assert_eq!(ka, "tenant-a/custom/cat.png");
    assert_eq!(kb, "tenant-b/custom/cat.png");

    // 2. Relative base_url with spaces is percent-encoded consistently before signing.
    let rel_builder = UrlBuilderFactory::create("/image proxy", Some("base-space-key")).expect("rel builder");
    let signed = rel_builder
        .get_url("summer photo.jpg", &params_from([("w", "80")]))
        .expect("signed url");
    assert!(signed.starts_with("/image%20proxy/summer%20photo.jpg?"));
    let (path, query) = signed.split_once('?').expect("query");
    let parsed = parse_query_string(Some(query), &SecurityLimits::default()).expect("parse");
    Signature::new("base-space-key")
        .expect("sig")
        .validate_request(path, &parsed)
        .expect("relative base with spaces verifies");

    // 3. Malformed WebP with absurd declared EXIF chunk length fails cleanly without giant allocation.
    let mut crafted_webp = Vec::new();
    crafted_webp.extend_from_slice(b"RIFF");
    crafted_webp.extend_from_slice(&44u32.to_le_bytes());
    crafted_webp.extend_from_slice(b"WEBP");
    // VP8X chunk (10 bytes payload, EXIF flag bit 3 = 0x08, 16x16 canvas).
    crafted_webp.extend_from_slice(b"VP8X");
    crafted_webp.extend_from_slice(&10u32.to_le_bytes());
    crafted_webp.extend_from_slice(&[0x08, 0, 0, 0, 15, 0, 0, 15, 0, 0]);
    // EXIF chunk claiming 0x7FFF_FF00 bytes while actual payload is 4 bytes.
    crafted_webp.extend_from_slice(b"EXIF");
    crafted_webp.extend_from_slice(&0x7FFF_FF00u32.to_le_bytes());
    crafted_webp.extend_from_slice(b"MM\x00*");
    assert!(Api::default().run(&crafted_webp, &Params::new()).is_err());

    // 4. Default Storage::metadata does NOT invoke read_bounded with usize::MAX.
    struct NoMetaStorage(MemoryStorage);
    impl laravel_rust_glide_core::Storage for NoMetaStorage {
        fn exists(&self, path: &str) -> Result<bool, GlideError> {
            self.0.exists(path)
        }
        fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, GlideError> {
            assert!(max_bytes <= 1024 * 1024, "unexpected unbounded read {max_bytes}");
            self.0.read_bounded(path, max_bytes)
        }
        fn write(&self, path: &str, bytes: &[u8]) -> Result<(), GlideError> {
            self.0.write(path, bytes)
        }
        fn delete_dir(&self, path: &str) -> Result<(), GlideError> {
            self.0.delete_dir(path)
        }
    }

    let source = MemoryStorage::new();
    let png = Image::create(8, 8).expect("img").to_png().expect("png");
    source.insert("tiny.png", png.into_bytes()).expect("insert");
    let mut cfg = ServerConfig::default();
    cfg.limits.max_output_bytes = 64 * 1024;
    let server = Server::new(source, NoMetaStorage(MemoryStorage::new()), cfg);
    let resp = server
        .get_image_response("tiny.png", &params_from([("fm", "png")]))
        .expect("response without unbounded metadata read");
    assert!(resp.last_modified.is_none());
}
