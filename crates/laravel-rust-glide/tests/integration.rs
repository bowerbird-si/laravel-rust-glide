//! End-to-end integration tests for the Laravel for Rust Glide adapter:
//! full HTTP routing through `GlideServiceProvider` and `GlideController::show`,
//! signed requests, disk caching, presets, watermarks, conditional 304 responses,
//! fail-closed signature rejection, traversal rejection, and pixel-bomb limits.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use laravel::Application;
use laravel::axum::body::to_bytes;
use laravel::axum::http::StatusCode;
use laravel::axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, EXPIRES, X_CONTENT_TYPE_OPTIONS,
};
use laravel::config::Env;
use laravel::config::filesystems::{Filesystems, LocalDisk};
use laravel::storage;
use laravel::testing::MakesHttpRequests as _;
use laravel_rust_glide::{
    GlideConfig, GlideController, GlideError, GlideServer, GlideServiceProvider, GlideUrl,
    SignatureAlgorithm, params_from, routes,
};
use laravel_rust_image_core::{Color, Image};

fn make_synthetic_png(w: u32, h: u32, color: Color) -> Vec<u8> {
    let mut img = Image::create(w, h).expect("create image");
    img.fill(color);
    img.to_png().expect("encode png").into_bytes()
}

fn build_app(
    source_dir: &std::path::Path,
    cache_dir: &std::path::Path,
    wm_dir: Option<&std::path::Path>,
    glide_cfg: GlideConfig,
) -> Application {
    let src_path = source_dir.to_path_buf();
    let cache_path = cache_dir.to_path_buf();
    let wm_path = wm_dir.map(std::path::Path::to_path_buf);

    Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(GlideServiceProvider);
        })
        .with_config(move |config, _| {
            let mut fs = Filesystems::default();
            fs.add_disk("glide-source", LocalDisk::new(&src_path));
            fs.add_disk("glide-cache", LocalDisk::new(&cache_path));
            if let Some(ref wm) = wm_path {
                fs.add_disk("glide-watermarks", LocalDisk::new(wm));
            }
            config.set(fs);
            config.set(glide_cfg);
        })
        .with_routing(|routing, _| {
            routing.routes(|route| {
                routes(route, "/img");
            });
        })
        .create()
}

#[tokio::test]
async fn serves_signed_preset_image_through_laravel_router_and_caches_on_disk() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.sign_key = Some("integration-secret-key".to_owned());
    cfg = cfg
        .with_default("q", "85")
        .with_preset("thumb", params_from([("w", "20"), ("h", "10"), ("fm", "png")]));

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg);
    app.boot().await.expect("boot app");

    let (signed_url, query_str) = app
        .scope(|| async {
            storage::disk("glide-source")
                .expect("source disk")
                .put(
                    "photos/banner.png",
                    make_synthetic_png(40, 20, Color::rgb(220, 40, 40)),
                )
                .await
                .expect("put source");

            let url_helper = app.resolve::<GlideUrl>().await;
            let signed = url_helper
                .preset("photos/banner.png", "thumb")
                .expect("signed url");
            let (_, q) = signed.split_once('?').expect("query");
            (signed.clone(), q.to_owned())
        })
        .await;

    // 1. Valid signed HTTP GET through the mounted Laravel route renders and caches the image.
    let res = app.get(&signed_url).await;
    res.assert_ok();
    res.assert_header("content-type", "image/png");
    res.assert_header("cache-control", "max-age=31536000, public");
    res.assert_header("x-content-type-options", "nosniff");
    let etag = res.header("etag").expect("etag header").to_owned();
    assert!(res.header("expires").is_some());
    assert!(
        res.header("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0)
            > 0
    );

    // 2. Conditional GET with matching ETag returns 304 Not Modified.
    let not_modified = app.get(&signed_url).header("if-none-match", &etag).await;
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(not_modified.header("etag"), Some(etag.as_str()));

    // 3. Cached bytes decode to 20x10 PNG, and delete_cache clears the cache directory.
    app.scope(|| async {
        let server = app.resolve::<GlideServer>().await;
        let mut parsed = params_from([("p", "thumb")]);
        for (k, v) in url::form_urlencoded::parse(query_str.as_bytes()) {
            parsed.insert(k.into_owned(), v.into_owned());
        }
        let img_resp = server
            .get_image_response("/img/photos/banner.png", &parsed)
            .await
            .expect("cached response");
        let decoded = Image::read(&img_resp.bytes).expect("decode output");
        assert_eq!(decoded.dimensions(), (20, 10));
        assert!(
            server
                .cache_file_exists("/img/photos/banner.png", &parsed)
                .await
                .expect("cache exists")
        );
        server
            .delete_cache("/img/photos/banner.png")
            .await
            .expect("delete cache");
        assert!(
            !server
                .cache_file_exists("/img/photos/banner.png", &parsed)
                .await
                .expect("cache deleted")
        );
    })
    .await;
}

#[tokio::test]
async fn rejects_unsigned_tampered_traversal_and_pixel_bomb_requests() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.sign_key = Some("strict-secret-key".to_owned());

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg.clone());
    app.boot().await.expect("boot app");

    let url_helper = GlideUrl::from_config(&cfg).expect("url helper");

    app.scope(|| async {
        storage::disk("glide-source")
            .expect("source disk")
            .put("sample.png", make_synthetic_png(32, 32, Color::rgb(40, 120, 200)))
            .await
            .expect("put");
    })
    .await;

    // Missing signature -> 403 Forbidden
    let res = app.get("/img/sample.png?w=16").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Tampered query -> 403 Forbidden
    let signed = url_helper
        .url("sample.png", &params_from([("w", "16")]))
        .expect("url");
    let tampered = signed.replace("w=16", "w=17");
    let res = app.get(&tampered).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Missing file with valid signature -> 404 Not Found
    let missing_url = url_helper
        .url("missing.png", &params_from([("w", "16")]))
        .expect("url");
    let res = app.get(&missing_url).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Pixel bomb even with valid signature -> 400 Bad Request
    let bomb_url = url_helper
        .url("sample.png", &params_from([("w", "99999")]))
        .expect("url");
    let res = app.get(&bomb_url).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // Unsigned server directly still rejects traversal paths -> 400 Bad Request
    app.scope(|| async {
        let mut unsigned_cfg = GlideConfig::default();
        unsigned_cfg.source_disk = "glide-source".to_owned();
        unsigned_cfg.cache_disk = "glide-cache".to_owned();
        unsigned_cfg.require_signature = false;
        let unsigned_server = GlideServer::from_config(&unsigned_cfg).expect("unsigned server");
        let res = GlideController::serve(&unsigned_server, "/img/../secret.png", None, None).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    })
    .await;
}

#[tokio::test]
async fn watermarks_loaded_only_from_watermarks_disk() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");
    let wm_dir = tempfile::tempdir().expect("wm dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.watermarks_disk = Some("glide-watermarks".to_owned());
    cfg.sign_key = Some("wm-secret".to_owned());

    let app = build_app(
        source_dir.path(),
        cache_dir.path(),
        Some(wm_dir.path()),
        cfg.clone(),
    );
    app.boot().await.expect("boot app");

    let url_helper = GlideUrl::from_config(&cfg).expect("url helper");

    app.scope(|| async {
        storage::disk("glide-source")
            .expect("src")
            .put("base.png", make_synthetic_png(40, 20, Color::rgb(20, 40, 200)))
            .await
            .expect("put src");
        storage::disk("glide-watermarks")
            .expect("wm")
            .put("logo.png", make_synthetic_png(10, 10, Color::rgb(220, 20, 180)))
            .await
            .expect("put wm");

        let server = app.resolve::<GlideServer>().await;
        let signed = url_helper
            .url("base.png", &params_from([("mark", "logo.png"), ("fm", "png")]))
            .expect("signed");
        let (path, query) = signed.split_once('?').expect("query");
        let res = GlideController::serve(&server, path, Some(query), None).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[CONTENT_TYPE], "image/png");
        assert_eq!(res.headers()[CACHE_CONTROL], "max-age=31536000, public");
        assert_eq!(res.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(res.headers().contains_key(CONTENT_LENGTH));
        assert!(res.headers().contains_key(EXPIRES));
        let bytes = to_bytes(res.into_body(), 1024 * 1024).await.expect("body");
        let img = Image::read(&bytes).expect("decode");
        let br = img.pick_color(39, 19).expect("pixel").channels();
        assert_eq!(br, [220, 20, 180, 255]);
    })
    .await;
}

#[test]
fn config_fails_closed_when_signature_required_without_key() {
    let cfg = GlideConfig::default();
    assert!(cfg.require_signature);
    assert!(matches!(cfg.validate(), Err(GlideError::InvalidConfig(_))));
    assert!(matches!(cfg.server_config(), Err(GlideError::InvalidConfig(_))));
}

#[test]
fn config_loads_env_overrides_and_redacts_debug() {
    let env = Env::from_iter([
        ("GLIDE_SOURCE_DISK", "media"),
        ("GLIDE_CACHE_DISK", "cache"),
        ("GLIDE_WATERMARKS_DISK", "watermarks"),
        ("GLIDE_SIGN_KEY", "env-super-secret"),
        ("GLIDE_SIGNATURE_ALGORITHM", "legacy-md5"),
        ("GLIDE_MAX_WIDTH", "2048"),
        ("GLIDE_MAX_BLUR", "16"),
    ]);
    let cfg = GlideConfig::from_env(&env).expect("from_env");
    assert_eq!(cfg.source_disk, "media");
    assert_eq!(cfg.cache_disk, "cache");
    assert_eq!(cfg.watermarks_disk.as_deref(), Some("watermarks"));
    assert_eq!(cfg.signature_algorithm, SignatureAlgorithm::LegacyMd5);
    assert_eq!(cfg.limits.max_width, 2048);
    assert_eq!(cfg.limits.max_blur, 16);

    let debug = format!("{cfg:?}");
    assert!(!debug.contains("env-super-secret"));
    assert!(debug.contains("[REDACTED]"));
}
