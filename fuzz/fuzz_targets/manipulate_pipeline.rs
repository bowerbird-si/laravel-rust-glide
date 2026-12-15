#![no_main]

use std::sync::OnceLock;

use laravel_rust_glide_core::{Api, MemoryStorage, SecurityLimits, parse_query_string};
use laravel_rust_image_core::Image;
use libfuzzer_sys::fuzz_target;

fn sample_png() -> &'static [u8] {
    static PNG: OnceLock<Vec<u8>> = OnceLock::new();
    PNG.get_or_init(|| {
        Image::create(16, 12)
            .and_then(|img| img.to_png())
            .map(|enc| enc.into_bytes())
            .unwrap_or_default()
    })
}

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    let mut limits = SecurityLimits::default();
    limits.max_input_bytes = 64 * 1024;
    limits.max_output_bytes = 64 * 1024;
    limits.max_watermark_bytes = 32 * 1024;
    limits.max_width = 128;
    limits.max_height = 128;
    limits.max_pixels = 16_384;
    limits.max_watermark_dimension = 64;
    limits.max_watermark_pixels = 4_096;
    limits.max_blur = 4;
    limits.max_zoom = 4.0;
    limits.max_border_width = 32;

    let api = Api::new(limits.clone());

    // Split arbitrary input into mode byte, query string slice, source bytes, and watermark bytes.
    let mode = data[0] % 3;
    let rest = &data[1..];
    let split = rest.len().min(96);
    let (query_bytes, image_bytes) = rest.split_at(split);
    let query_str = String::from_utf8_lossy(query_bytes);
    let mut params = parse_query_string(Some(&query_str), &limits).unwrap_or_default();

    match mode {
        // Fuzz manipulation parameters against a known valid PNG.
        0 => {
            let _ = api.run(sample_png(), &params);
        }
        // Fuzz arbitrary untrusted source bytes through header pre-checks and decoder.
        1 => {
            let _ = api.run(image_bytes, &params);
        }
        // Fuzz arbitrary watermark bytes through watermark confinement, pre-checks, and compositing.
        _ => {
            let watermarks = MemoryStorage::new();
            let _ = watermarks.insert("wm.bin", image_bytes.to_vec());
            params.insert("mark".to_owned(), "wm.bin".to_owned());
            let _ = api.run_with_watermarks(sample_png(), &params, &watermarks);
        }
    }
});
