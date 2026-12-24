# Repository Guidelines (`videourl`)

## 1. Architecture Overview
`videourl` is a lightweight, cross-platform Rust media URL extraction library (`cdylib` + `rlib`) with a C-compatible FFI layer (`include/videourl.h`) and optional Android JNI bindings (`src/jni_android.rs`).

### Core Modules (`src/`)
- `types.rs`: Error code catalog (`0..18`), `ExtractResult` JSON schema, and resolution scoring.
- `locale.rs`: System locale detection (`GetUserDefaultLocaleName` on Windows, `set_locale` override) and `Accept-Language` formatting.
- `config.rs`, `rules_guard.rs`, `site_rules.rs`: Embedded `config/rules.json` fallback, schema validation, and runtime rules hot-reload.
- `cache.rs`: Thread-safe LRU in-memory URL cache with TTL, jitter, and `?expire=` awareness.
- `http_client.rs`: Reusable `reqwest` (`rustls-tls`, HTTP/2, Brotli/Gzip/Deflate) client with per-domain Cookie Jar, Token Bucket + jitter, and HTTP `429` Circuit Breaker.
- `js_solver.rs` + `third_party/quickjs/`: Statically linked `quickjs-ng` sandbox for YouTube signature (`sig`) and `n`-parameter challenges.
- `delivery.rs`, `media_check.rs`: Stream reachability checks and delivery normalization.
- `extractors/`:
  - `mod.rs`, `common.rs`: URL normalization, retry cache keys, and platform dispatch.
  - `youtube/`: Modular YouTube extractor (`mod.rs`, `account.rs`, `cipher.rs`, `client_health.rs`, `innertube.rs`, `js_split.rs`, `player_response.rs`, `player_script.rs`, `visitor.rs`).
  - `tiktok.rs`, `instagram.rs`, `kwai.rs`, `others.rs`: Platform-specific and generic extractors.
- `search.rs`, `feeds.rs`, `yt_actions.rs`: Search, authenticated YouTube / YouTube Music feeds (`SAPISIDHASH`), and account actions.
- `lib.rs`: C-ABI exports (`extern "C"`), `catch_unwind` boundary, `get_version()`, and `malloc`/`free_result` ownership.
- `jni_android.rs`: `#[cfg(target_os = "android")]` JNI entry points.
- `include/videourl.h`: Canonical C header for third-party FFI consumers.

## 2. Mandatory Testing Policy (Every New Function & Change)
1. **Test Every New Function:** Whenever a new public/internal function, extractor, parser, or FFI export is added or modified, you **must** write corresponding automated tests before committing:
   - **Unit tests:** Add `#[cfg(test)] mod tests` inside the module covering happy paths, malformed inputs, and boundary conditions.
   - **FFI / C-ABI tests:** Add integration tests in `tests/smoke_and_abi.rs` (or `tests/feeds_playlists.rs` for feed/playlist behavior) verifying null-pointer safety, UTF-8 handling, `ERR_BUFFER_TOO_SMALL`, and memory ownership (`free_result`).
2. **Offline Determinism:** Unit and ABI tests must run deterministically offline (use `std::net::TcpListener` mocks or fixture strings; mark live-network tests with `#[ignore = "uses network"]`).
3. **Pre-Commit Gate:** Always run and pass all three checks before committing:
   ```bash
   cargo fmt --check
   cargo clippy --all-targets
   cargo test
   ```

## 3. Mandatory FFI & Memory Safety Rules
1. Never return Rust `String`, `Vec`, or trait objects across `extern "C"` boundaries.
2. Heap-allocated strings returned to callers MUST be allocated via `malloc` and released by callers via `free_result(ptr)`.
3. Static read-only strings (`get_version()`, `error_code_name()`) MUST NOT be freed.
4. Every `extern "C"` entry point MUST wrap execution in `std::panic::catch_unwind` so Rust panics never unwind across FFI.
5. Never use `.unwrap()` or `.expect()` on untrusted network, JSON, or caller FFI inputs in library code.
6. Never log or return raw cookie values or session tokens in JSON responses.

## 4. Architecture & Coding Best Practices
- **Single Responsibility:** Keep platform-specific logic inside `src/extractors/` and transport/rate-limiting inside `src/http_client.rs`. Do not couple UI or host-app logic into this repository.
- **No Duplicated Logic:** Reuse shared helpers in `src/extractors/common.rs`, `src/site_rules.rs`, and `src/http_client.rs`.
- **Language:** All code comments, docstrings, error messages, documentation, and commit messages MUST be in **English**.
- **Commits:** Follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `build:`, `ci:`).
