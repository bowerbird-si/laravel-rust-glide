# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). See the README for
versioning rules: while the version is `0.x`, a minor release may break, a patch release does not.

## [Unreleased]

## [0.1.0] - 2026-12-15

### Added

- `laravel-rust-glide-core`: framework-free Rust port of `league/glide` 4.2.1 with all 14 image manipulators, `xxh3` disk caching, constant-time HMAC-SHA256 URL signing (plus opt-in constant-time legacy MD5 mode), capability-confined `LocalStorage`, and pre-decode security limits.
- `laravel-rust-glide`: Laravel for Rust 0.3 adapter with `GlideServiceProvider`, `GlideConfig`, `GlideServer` (bounded render concurrency, detached singleflight miss coalescing, auto-derived cache namespacing, generation-bound conditional `304 Not Modified`), `GlideController`, route helpers, and `GlideUrl`.
- PHP 8.4 conformance oracle and 153 verified fixtures covering helpers, signatures, URL builder, server lifecycle, and all manipulators.
