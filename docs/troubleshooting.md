# Troubleshooting

Diagnose common HTTP status codes, configuration errors, signature mismatches, missing watermarks, and cache deletion failures in laravel-rust-glide.

## HTTP 403 Forbidden (`Invalid or missing image signature.`)

- **Cause:** `GlideConfig::require_signature` is `true` (default) and the request either lacks the `s` query parameter or the signature was computed over a different path or parameter set.
- **Fix:** Generate URLs with `GlideUrl` or `UrlBuilder` using the same `GLIDE_SIGN_KEY`, `GLIDE_SIGNATURE_ALGORITHM`, and `GLIDE_BASE_URL` prefix as the mounted route. If a reverse proxy strips or rewrites `/img` before forwarding to Laravel, align `GLIDE_BASE_URL` with the path `request.path()` receives.

## HTTP 400 Bad Request (`Invalid image request.`)

- **Cause:** One of `GlideError::InvalidPath`, `InvalidFormat`, `UnsupportedFormat`, or `LimitExceeded` triggered before or during processing. Common triggers include `..` or percent-encoded `%2e%2e` segments, double slashes (`//`), requesting `fm=tiff`/`heic`/`jxl` or `fm=avif` without the `avif` Cargo feature, or exceeding `SecurityLimits` (`w`/`h`, `dpr`, `zoom`, `markw`/`markh`, `border`, or parameter count).
- **Fix:** Verify the requested parameters against your configured `SecurityLimits` and supported formats (`jpg`, `pjpg`, `png`, `gif`, `webp`, and `avif` with `--features avif`).

## HTTP 404 Not Found (`Image not found.`)

- **Cause:** The resolved source path does not exist on `source_disk`, or `base_url` / `source_path_prefix` stripped or prefixed the wrong segment.
- **Fix:** Check `server.get_source_path(request_path)` against the actual relative key stored on `GLIDE_SOURCE_DISK`.

## Startup or container resolution error: `GLIDE_SIGN_KEY is required`

- **Cause:** `GlideConfig::validate()` fails closed when `require_signature` is `true` and `GLIDE_SIGN_KEY` is unset or empty.
- **Fix:** Set `GLIDE_SIGN_KEY` in `.env` or your deployment secret manager.

## `GlideError::CacheDeletionUnsupported`

- **Cause:** `delete_cache` was called with `group_cache_in_folders = false`.
- **Fix:** Leave `GLIDE_GROUP_CACHE_IN_FOLDERS=true` (the default) when per-image cache invalidation is needed.

## Watermark parameter `mark` has no visible effect

- **Cause:** Either `GLIDE_WATERMARKS_DISK` is unset, or the watermark file does not exist at `<watermarks_path_prefix>/<mark>` on that disk.
- **Fix:** Configure a dedicated disk in `Filesystems`, set `GLIDE_WATERMARKS_DISK`, and place watermark assets on that disk. Watermarks are never read from the source disk.
