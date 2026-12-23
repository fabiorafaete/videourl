# videourl — Lightweight Cross-Platform Rust Media URL Extraction Library (FFI / C-ABI / JNI)

[![CI](https://img.shields.io/badge/CI-GitHub%20Actions-2088FF?logo=githubactions&logoColor=white)](.github/workflows/ci.yml)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/License-AGPL--3.0--or--later-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![Status: Alpha](https://img.shields.io/badge/Status-Early%20Alpha-yellow)](#disclaimer)

`videourl` is a fast, lightweight, cross-platform **Rust media URL extraction library** (`cdylib` + `rlib`) designed to resolve direct streaming URLs (MP4, WebM, audio-only, HLS) and metadata without heavy external runtimes like Chromium, Node.js, or Python.

> **Project Stage:** Early Alpha (`0.1.0-alpha`). APIs, rules, and extractors are actively evolving.

---

## Features
- **Zero Heavy Runtime Dependencies:** Pure Rust (`reqwest` + `rustls-tls`, HTTP/2, Brotli/Gzip/Deflate) paired with an embedded, sandboxed `quickjs-ng` engine for YouTube cipher (`sig` / `n`) evaluation.
- **C-Compatible FFI (`include/videourl.h`):** Clean C-ABI (`videourl.dll`, `libvideourl.so`, `libvideourl.dylib`) consumable from C/C++, Nim, C#, Python, Go, or Kotlin/JNI.
- **Authenticated YouTube & YouTube Music Support:** Import browser cookies (`cookies.txt` or `Cookie:` header) for personal feeds, liked tracks, playlists, search, and account actions (`SAPISIDHASH`).
- **Multi-Platform Extractors:** Primary focus on **YouTube** and **YouTube Shorts**, plus **TikTok**, **Instagram**, **Kwai**, X/Twitter, Facebook, Reddit, Pinterest, Vimeo, Dailymotion, Twitch Clips, and generic OpenGraph/HTML fallback.
- **Built-in Anti-Blocking Layer:** Per-domain Cookie Jar, LRU in-memory cache with TTL/jitter, Token Bucket rate smoothing, HTTP `429` Circuit Breaker (`Retry-After`), and dynamic `config/rules.json` hot-reload.

## Architecture Overview
```text
videourl/
├── Cargo.toml              # Rust crate & release size optimization profile
├── build.rs                # Compiles embedded quickjs-ng C sandbox
├── include/videourl.h      # Canonical C-ABI header
├── config/rules.json       # Embedded & hot-reloadable platform rules
├── third_party/quickjs/    # quickjs-ng (MIT)
├── src/
│   ├── lib.rs              # C-ABI exports + panic boundary
│   ├── jni_android.rs      # Android JNI bindings (#[cfg(target_os = "android")])
│   ├── http_client.rs      # rustls HTTP/2 client, Cookie Jar, rate limiter
│   ├── js_solver.rs        # QuickJS-ng signature & n-challenge solver
│   ├── extractors/         # Platform-specific extractors
│   ├── search.rs           # Video search endpoints
│   ├── feeds.rs            # Authenticated YouTube / YouTube Music feeds
│   └── yt_actions.rs       # Authenticated likes, playlists, comments
└── docs/                   # Build guides & FFI documentation
```

## Supported Platforms
- **Windows:** Native `videourl.dll` (`x86_64-pc-windows-gnu` / `msvc`) — see [docs/BUILD_WINDOWS.md](docs/BUILD_WINDOWS.md).
- **Android (API 30+ / Android 11–16):** Native `libvideourl.so` (`arm64-v8a`, `armeabi-v7a`, `x86_64`) via `cargo-ndk` + JNI — see [docs/BUILD_ANDROID.md](docs/BUILD_ANDROID.md).
- **Linux / macOS / Third-party FFI:** Standard C-ABI (`cdylib`) documented in [docs/FFI_ABI.md](docs/FFI_ABI.md) and [include/videourl.h](include/videourl.h).

## Building from Source
### Windows / Desktop
```bash
cargo build --release
cargo test
```

### Android (`libvideourl.so`)
```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --locked
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -P 30 -o ./out/jniLibs build --release
```

## Cookie Support
Host applications can pass Netscape `cookies.txt` content or `Cookie:` headers at runtime via `set_cookies("youtube", raw)` or `load_cookies_file(path)` to access authenticated feeds, playlists, and age-restricted streams. Cookies are kept isolated per root domain in memory and are **never** logged or returned in extraction JSON payloads.

## Update Strategy (Design Only)
`videourl` does **not** self-overwrite binaries at runtime. Host applications can query `get_version()` (library semver) and `get_rules_version()` / `update_rules_json()` to manage updates cleanly out-of-band. See [docs/UPDATE_STRATEGY.md](docs/UPDATE_STRATEGY.md).

## Security & Privacy
- All `extern "C"` boundaries catch panics and enforce strict response size limits.
- Never share `cookies.txt`, `SAPISID`, `SID`, or personal tokens in GitHub issues. See [SECURITY.md](SECURITY.md).

## Contributing
Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) before opening a Pull Request.

## License
Licensed under the **GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`)** — see [LICENSE](LICENSE). Embedded `quickjs-ng` is MIT-licensed ([third_party/quickjs/LICENSE](third_party/quickjs/LICENSE)).

## Disclaimer
This software is intended strictly for lawful personal media playback, interoperability research, and authorized access. Users are solely responsible for complying with applicable laws and platform Terms of Service.
