# Security

Trust boundaries, constant-time HMAC-SHA256 URL verification, path containment, pre-decode pixel-bomb caps, and operator responsibilities for laravel-rust-glide.

Report security vulnerabilities privately through GitHub private vulnerability reporting as described in [SECURITY.md](../SECURITY.md). The full maintainer threat model lives in [design/threat-model.md](../design/threat-model.md).

## What the package enforces

- **Constant-time URL signature verification before work:** `Signature` defaults to HMAC-SHA256 over the canonical path and sorted query string (`SignatureAlgorithm::HmacSha256`) and compares tokens with `subtle::ConstantTimeEq`. Both `Server::make_image` and `GlideController::show` verify signatures before checking or reading any disk or decoding image bytes. `GlideConfig` fails closed (`require_signature = true`) when no signing key is configured, and redacts the signing key in `Debug` output.
- **Path containment on every disk:** `resolve_source_path`, `resolve_watermark_path`, and `validate_cache_path` reject null bytes, control characters, backslashes, double slashes, scheme prefixes (`://`), Windows drive prefixes, and `.` / `..` segments in both raw and percent-decoded forms. `LocalStorage` canonicalizes its root and blocks symlinks escaping the root; the Laravel adapter uses `laravel::storage::Disk` containment.
- **Watermark isolation:** Watermark files (`mark`) are read exclusively from the configured watermarks disk and prefix, never from the source disk or arbitrary filesystem paths.
- **Pre-decode pixel-bomb and CPU limits:** `SecurityLimits` enforces hard caps before decoding source bytes: parameter count (default 64), parameter value length (default 1024 bytes), encoded source size (default 32 MiB), encoded watermark size (default 8 MiB), width and height (default 4096 px), total pixel area (default 16 MP), `dpr` (up to 8.0), focal-crop `zoom` (default 10.0), Gaussian `blur` passes (default 32), watermark dimensions (default 2048 px), and border width (default 1024 px).
- **Safe response headers and error bodies:** `Content-Type` is derived from magic-byte detection of the encoded bytes (never echoed from user input), responses include `X-Content-Type-Options: nosniff`, and HTTP error responses return fixed generic messages without leaking filesystem paths.
- **Memory safety:** Both crates enforce `#![forbid(unsafe_code)]`, `clippy::unwrap_used = "deny"`, and `clippy::expect_used = "deny"`, with libFuzzer targets covering untrusted path/parameter parsing and the manipulation pipeline.

## What your application must still do

- **Use a high-entropy signing key:** Generate at least 32 random bytes for `GLIDE_SIGN_KEY` and rotate it if exposed. Keep `GLIDE_REQUIRE_SIGNATURE=true` on every internet-facing route.
- **Rate-limit and front with a CDN:** Put HTTP rate limiting and a CDN or reverse-proxy cache in front of `/img/*` to absorb cache-miss traffic spikes.
- **Bound cache disk growth:** Configure a cache storage lifecycle rule or eviction job on `GLIDE_CACHE_DISK` if your application signs many dynamic parameter combinations.
- **Avoid `legacy-md5` for new deployments:** Use `GLIDE_SIGNATURE_ALGORITHM=legacy-md5` only while migrating existing signed URLs, then switch to `hmac-sha256`.
