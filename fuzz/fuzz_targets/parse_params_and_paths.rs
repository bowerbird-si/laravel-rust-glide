#![no_main]

use laravel_rust_glide_core::{
    Dimension, GlideColor, SecurityLimits, ServerConfig, Signature, UrlBuilder, parse_query_string,
    resolve_source_path, resolve_watermark_path, validate_cache_path,
};
use libfuzzer_sys::fuzz_target;

fn assert_safe_relative_path(path: &str) {
    assert!(!path.starts_with('/'));
    assert!(!path.contains('\\'));
    assert!(!path.contains('\0'));
    assert!(!path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == ".."));
}

fuzz_target!(|data: &[u8]| {
    let Ok(input) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(resolved) = resolve_source_path(input, "img", "src") {
        assert_safe_relative_path(&resolved);
    }

    if let Ok(wm) = resolve_watermark_path(input, "marks") {
        assert_safe_relative_path(&wm);
    }

    if let Ok(cp) = validate_cache_path(input) {
        assert_safe_relative_path(&cp);
    }

    let _ = GlideColor::parse(input).formatted();
    let _ = Dimension::new(100, 100, 2.0).get(input);

    let limits = SecurityLimits::default();
    let params = parse_query_string(Some(input), &limits).unwrap_or_default();

    let cfg = ServerConfig::default();
    if let Ok(cp) = cfg.resolve_cache_path(input, &params) {
        assert_safe_relative_path(&cp);
    }
    if let Ok(sig) = Signature::new("fuzz-secret") {
        let _ = sig.validate_request(input, &params);
        let builder = UrlBuilder::new("https://example.test/img", Some(sig));
        let _ = builder.get_url(input, &params);
    }
});
