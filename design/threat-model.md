# Threat model

`laravel-rust-glide` serves on-the-fly image manipulations over HTTP from configured source and watermark storage disks and caches rendered outputs on a cache disk. Every request path and query parameter comes from untrusted HTTP clients.

## Trust boundaries

| Trusted | Untrusted |
| --- | --- |
| Application configuration (`ServerConfig`, `GlideConfig`, signing secret key, configured disks, presets, `SecurityLimits`, custom cache path resolver) | Incoming HTTP request paths, query parameters (`w`, `h`, `fit`, `dpr`, `crop`, `blur`, `border`, `mark*`, `fm`, `q`, `p`, `s`), and percent-encoded segments |
| Watermark assets placed by operators on the configured watermarks disk | Source image bytes uploaded by users (potentially malformed, oversized, SVG payloads, or decompression bombs) |

Adversaries:

- A remote HTTP client attempting to forge or brute-force image manipulation parameters without a valid signature to exhaust CPU, memory, or cache disk space.
- A remote HTTP client supplying path traversal payloads (`..`, `%2e%2e%2f`, `%2f`, `\\`, null bytes, scheme prefixes, double slashes) in source paths or `mark` watermark names to read arbitrary files outside configured disks or overwrite arbitrary paths on the cache disk.
- A remote client sending pixel-bomb parameters (huge `w`/`h`, high `dpr`, extreme `fit=crop-x-y-zoom`, huge `blur`, huge `markw`/`markh`, huge `border`, or excessive parameter counts) or malformed/oversized source image files.

## Assets

- Server CPU, RAM, and cache disk availability against unsigned or oversized manipulation requests.
- Confidentiality of server files outside the configured source, cache, and watermarks disks.
- Secrecy of the URL signing key (`sign_key`).
- Integrity of cached image outputs and response headers (`Content-Type` derived from magic bytes, never user-supplied strings).

## Threats and mitigations

| Threat | Mitigation | Where |
| --- | --- | --- |
| Unsigned or tampered URL parameters exhausting CPU or filling the cache disk | `Signature` signs canonical request paths and sorted parameters with HMAC-SHA256 by default and verifies every token in constant time (`subtle::ConstantTimeEq`) before any disk read, image decode, or cache write. Empty signing keys are rejected and `Debug` output redacts the key. The Laravel route enforces signature verification by default. | `crates/laravel-rust-glide-core/src/signature.rs`, `crates/laravel-rust-glide-core/src/server.rs`, `crates/laravel-rust-glide/src/controller.rs` |
| Path traversal or absolute path escape in source paths, cache paths, or watermark names | `path.rs` rejects null bytes, control characters, backslashes, double slashes, scheme identifiers (`://`), Windows drive prefixes, `.` and `..` segments in both raw and percent-decoded forms. `resolve_watermark_path` and `validate_cache_path` (including custom resolver outputs) also reject leading slashes. `LocalStorage` walks every path component from its canonicalized root and blocks symlinks whose target escapes the root. The Laravel adapter delegates disk access to `laravel::storage::Disk`, which enforces disk root confinement. | `crates/laravel-rust-glide-core/src/path.rs`, `crates/laravel-rust-glide-core/src/storage.rs` |
| Pixel bombs and CPU/memory exhaustion via query parameters | `SecurityLimits::pre_check_params` runs before decoding any source bytes: caps parameter count (default 64), parameter value length (default 1024 bytes), requested `w`/`h` and `w*h` scaled by `dpr` (default 4096x4096, 16 MP, `dpr <= 8`), `markw`/`markh` (default 2048 px), and `border` width (default 1024 px). During manipulation, focal-crop `zoom` is capped (`max_zoom`, default 10.0), intermediate scaled dimensions are re-checked before allocation, `blur` passes are capped (`max_blur`, default 32), and `border=...,expand` checks expanded canvas dimensions. | `crates/laravel-rust-glide-core/src/limits.rs`, `crates/laravel-rust-glide-core/src/manipulators.rs` |
| Malformed raster files, SVG injection, or decompression bombs | Source and watermark reads are bounded (`max_input_bytes = 32 MiB`, `max_watermark_bytes = 8 MiB`). Decoding runs through `laravel-rust-image-core`, which rejects SVG inputs, enforces pre-decode header dimension and allocation limits, and forbids `unsafe` code. | `crates/laravel-rust-glide-core/src/limits.rs`, `crates/laravel-rust-glide-core/src/storage.rs` |
| Watermark reads escaping the watermarks disk | Watermarks are loaded exclusively from the dedicated watermarks storage backend (`NoStorage` when unconfigured) using `resolve_watermark_path`, never from the source disk or arbitrary filesystem paths. | `crates/laravel-rust-glide-core/src/manipulators.rs`, `crates/laravel-rust-glide-core/src/path.rs` |
| MIME sniffing or header injection via `fm` or filenames | `Content-Type` is always selected from a fixed allowlist of static MIME strings determined by magic-byte inspection (`detect_mime_type`) of the encoded bytes, never echoed from query strings or filenames. | `crates/laravel-rust-glide-core/src/manipulators.rs`, `crates/laravel-rust-glide-core/src/server.rs` |
| Parser panics on untrusted paths or query strings | `#![forbid(unsafe_code)]`, `clippy::unwrap_used = "deny"`, and `clippy::expect_used = "deny"` apply to all library code. Fuzz targets exercise path/param parsing and the manipulation pipeline with committed seed corpora. | `Cargo.toml`, `fuzz/` |

## Assumptions

- Operators configure a high-entropy signing key (`GLIDE_SIGN_KEY`) and keep URL signing enabled in production.
- Applications apply HTTP rate limiting and CDN/reverse-proxy caching in front of the Glide endpoint for high-traffic workloads.
- Operators who opt into `SignatureAlgorithm::LegacyMd5` during a migration from existing URLs migrate to the default HMAC-SHA256 algorithm once legacy URLs expire.

## Pre-release verification

Before releasing, run the independent `review-port` audit, the independent `gpt-6.2-astra` security review at `xhigh`, all conformance and security tests, and the fuzz targets over their seed corpora.
