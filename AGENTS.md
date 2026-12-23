# Repository Guidelines (`videourl`)

## 1. Architecture Overview
`videourl` is a lightweight, cross-platform Rust media URL extraction library (`cdylib` + `rlib`) with a C-compatible FFI layer and optional Android JNI bindings.

- `src/types.rs`: Error code catalog (`0..18`), `ExtractResult` JSON schema, resolution scoring.
- `src/locale.rs`: System locale detection (`GetUserDefaultLocaleName` on Windows, `set_locale` override) and `Accept-Language` formatting.
- `src/config.rs`, `src/rules_guard.rs`, `src/site_rules.rs`: Embedded `config/rules.json` fallback, validation, and runtime rules updates.
- `src/cache.rs`: Thread-safe LRU in-memory URL cache with TTL, jitter, and `?expire=` awareness.
- `src/http_client.rs`: Reusable `reqwest` (`rustls-tls`, HTTP/2, Brotli/Gzip/Deflate) client with per-domain Cookie Jar, Token Bucket + jitter, and `429` Circuit Breaker.
- `src/js_solver.rs` + `third_party/quickjs/`: Statically linked `quickjs-ng` sandbox for YouTube signature (`sig`) and `n`-parameter challenges.
- `src/delivery.rs`, `src/media_check.rs`: Stream reachability verification and delivery normalization.
- `src/extractors/`: Platform-agnostic extractors (`youtube/`, `tiktok.rs`, `instagram.rs`, `kwai.rs`, `others.rs`, `common.rs`, `mod.rs`).
- `src/search.rs`, `src/feeds.rs`, `src/yt_actions.rs`: Search, authenticated YouTube/YouTube Music feeds (`SAPISIDHASH`), and account actions.
- `src/lib.rs`: C-ABI exports (`extern "C"`), `catch_unwind` boundary, and `malloc`/`free_result` ownership.
- `src/jni_android.rs`: `#[cfg(target_os = "android")]` JNI entry points.
- `include/videourl.h`: Canonical C header for third-party FFI consumers.

## 2. Mandatory FFI & Memory Rules
1. Never return Rust `String`, `Vec`, or trait objects across `extern "C"` boundaries.
2. Heap-allocated strings returned to callers MUST be allocated via `malloc` and released by callers via `free_result(ptr)`.
3. Static read-only strings (`get_version()`, `error_code_name()`) MUST NOT be freed.
4. Every `extern "C"` entry point MUST wrap execution in `std::panic::catch_unwind` so Rust panics never unwind across FFI.
5. Never log or return raw cookie values or session tokens in JSON responses.

## 3. Coding & Git Conventions
- **Language:** All code comments, docstrings, error messages, documentation, and commit messages MUST be in **English**.
- **Commits:** Follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `build:`, `ci:`, `chore:`).
- **Keep it lean:** Avoid adding heavy dependencies or platform-specific UI code inside this repository.
- **Verification before commit:** Run `cargo fmt --check`, `cargo clippy --all-targets`, and `cargo test`.
