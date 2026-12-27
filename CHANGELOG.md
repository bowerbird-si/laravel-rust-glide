# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). See the README for
versioning rules: while the version is `0.x`, a minor release may break, a patch release does not.

## [Unreleased]

## [0.4.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5) and `laravel-rust-image-core` 0.6 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5) and `laravel-rust-image-core` 0.6 (was 0.5).

### Migration from 0.3
Update both dependencies if you use the Laravel adapter.
Before:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-glide = "0.3"
```

After:

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-glide = "0.4"
```

If you use only `laravel-rust-glide-core`, update it to `"0.4"`. The core crate remains independent of Laravel; its `laravel-rust-image-core` dependency moved to 0.6, with the same API.

## [0.3.0] - 2026-12-23

Requires `laravel-rust` 0.5 (was 0.4) and `laravel-rust-image-core` 0.5 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4) and `laravel-rust-image-core` 0.5 (was 0.3).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.

### Fixed

- The install commands and requirement lines in the README and the guides name the current versions.

### Migration from 0.2

Update both dependencies if you use the Laravel adapter.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-glide = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-glide = "0.3"
```

If you use only `laravel-rust-glide-core`, update it to `"0.3"`. The core crate remains independent of Laravel; its `laravel-rust-image-core` dependency moved from 0.3 to 0.5, with the same API.

## [0.2.0] - 2026-12-17

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).

### Migration from 0.1

Update both dependencies if you use the Laravel adapter.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-glide = "0.1"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-glide = "0.2"
```

If you use only `laravel-rust-glide-core`, update it to `"0.2"`. The core crate remains independent of Laravel.

## [0.1.0] - 2026-12-15

### Added

- `laravel-rust-glide-core`: framework-free Rust port of `league/glide` 4.2.1 with all 14 image manipulators, `xxh3` disk caching, constant-time HMAC-SHA256 URL signing (plus opt-in constant-time legacy MD5 mode), capability-confined `LocalStorage`, and pre-decode security limits.
- `laravel-rust-glide`: Laravel for Rust 0.3 adapter with `GlideServiceProvider`, `GlideConfig`, `GlideServer` (bounded render concurrency, detached singleflight miss coalescing, auto-derived cache namespacing, generation-bound conditional `304 Not Modified`), `GlideController`, route helpers, and `GlideUrl`.
- PHP 8.4 conformance oracle and 153 verified fixtures covering helpers, signatures, URL builder, server lifecycle, and all manipulators.
