# videourl — Lightweight Cross-Platform Rust Media URL Extraction Library (FFI / C-ABI / JNI)

[![CI](https://img.shields.io/badge/CI-GitHub%20Actions-2088FF?logo=githubactions&logoColor=white)](.github/workflows/ci.yml)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/License-AGPL--3.0--or--later-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![Status: Alpha](https://img.shields.io/badge/Status-Early%20Alpha-yellow)](#disclaimer)

`videourl` is a fast, lightweight, cross-platform **Rust media URL extraction library** (`cdylib` + `rlib`) designed to resolve direct streaming URLs (MP4, WebM, audio-only, HLS) and metadata without heavy external runtimes like Chromium, Node.js, or Python.

Instead of spawning external CLI processes, `videourl` embeds a **browser-like HTTP/2 + `rustls` transport**, an **isolated per-domain Cookie Jar**, a **cascade fallback extractor pipeline**, and a **sandboxed `quickjs-ng` JavaScript engine** into a single native shared library (`videourl.dll` on Windows, `libvideourl.so` on Android/Linux, `libvideourl.dylib` on macOS).

> **Project Stage:** Early Alpha (`0.1.0-alpha`). APIs, rules, and extractors are actively evolving.

---

## Features
- **Zero Heavy Runtime Dependencies:** Pure Rust (`reqwest` + `rustls-tls`, HTTP/2, Brotli/Gzip/Deflate) paired with an embedded, statically linked `quickjs-ng` engine (`third_party/quickjs/`) for YouTube cipher (`sig` / `n`) evaluation.
- **C-Compatible FFI (`include/videourl.h`):** Clean C-ABI (`videourl.dll`, `libvideourl.so`, `libvideourl.dylib`) consumable from C/C++, Nim, C#, Python, Go, or Kotlin/JNI.
- **Authenticated YouTube & YouTube Music Support:** Import browser cookies (`cookies.txt` or `Cookie:` header) for personal feeds, liked tracks, playlists, search, and account actions (`SAPISIDHASH`).
- **Cascade Multi-Platform Extractors:** Primary focus on **YouTube** (multi-client rotation + health tracking) and **YouTube Shorts**, plus **TikTok**, **Instagram**, **Kwai**, X/Twitter, Facebook, Reddit, Pinterest, Vimeo, Dailymotion, Twitch Clips, and generic OpenGraph/HTML fallback.
- **Built-in Anti-Blocking & Resilience Layer:** Per-domain Cookie Jar, LRU in-memory cache with TTL/jitter, Token Bucket rate smoothing, HTTP `429` Circuit Breaker (`Retry-After`), stream reachability verification, and dynamic `config/rules.json` hot-reload.

## Architecture Overview
```text
videourl/
├── Cargo.toml              # Rust crate & size-optimized release profile
├── build.rs                # Compiles embedded quickjs-ng C sandbox
├── exports.def             # Windows symbol export mapping
├── include/videourl.h      # Canonical C-ABI header
├── config/rules.json       # Embedded & hot-reloadable platform rules
├── third_party/quickjs/    # quickjs-ng (MIT)
├── src/
│   ├── lib.rs              # C-ABI exports, get_version(), panic boundary
│   ├── jni_android.rs      # Android JNI bindings (#[cfg(target_os = "android")])
│   ├── http_client.rs      # rustls HTTP/2 client, Cookie Jar, rate limiter
│   ├── js_solver.rs        # QuickJS-ng signature & n-challenge solver
│   ├── delivery.rs         # Stream verification & fallback selection
│   ├── media_check.rs      # Lightweight media endpoint reachability checks
│   ├── cache.rs            # Thread-safe LRU cache with TTL & ?expire= cap
│   ├── config.rs           # Rules loader, ETag/304 & validation guards
│   ├── extractors/         # Modular platform extractors (youtube/, tiktok, etc.)
│   ├── search.rs           # Video search endpoints
│   ├── feeds.rs            # Authenticated YouTube / YouTube Music feeds
│   └── yt_actions.rs       # Authenticated likes, playlists, comments
├── tests/                  # Offline unit, ABI, and feed/playlist tests
└── docs/                   # Build guides & FFI documentation
```

## Supported Platforms
- **Windows:** Native `videourl.dll` (`x86_64-pc-windows-gnu` / `msvc`) — see [docs/BUILD_WINDOWS.md](docs/BUILD_WINDOWS.md).
- **Android (API 30+ / Android 11–16):** Native `libvideourl.so` (`arm64-v8a`, `armeabi-v7a`, `x86_64`) via `cargo-ndk` + JNI — see [docs/BUILD_ANDROID.md](docs/BUILD_ANDROID.md).
- **Linux / macOS / Third-party FFI:** Standard C-ABI (`cdylib`) documented in [docs/FFI_ABI.md](docs/FFI_ABI.md) and [include/videourl.h](include/videourl.h).

## Building from Source
Requires stable Rust and a C compiler (MinGW-w64 or MSVC on Windows, `cc` elsewhere) for `third_party/quickjs/`.

### Windows / Desktop
```bash
cargo build --release   # target/release/videourl.dll (.so on Linux, .dylib on macOS)
```

### Android (`libvideourl.so`)
Requires the Android NDK (r27+) with `ANDROID_NDK_HOME` set.
```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --locked
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -P 30 -o ./out/jniLibs build --release
```

### Tests
```bash
cargo fmt --check
cargo clippy --all-targets
cargo test                       # offline and deterministic
cargo test -- --ignored          # optional: uses the real network
cargo ndk -t arm64-v8a check     # src/jni_android.rs is only compiled for Android
```

## Cookie Support
Host applications can pass Netscape `cookies.txt` content or `Cookie:` headers at runtime via `set_cookies("youtube", raw)` or `load_cookies_file(path)` to access authenticated feeds, playlists, and age-restricted streams. Cookies are kept isolated per root domain in memory and are **never** logged or returned in extraction JSON payloads.

The account is not used to open a video that works without it. When YouTube answers "sign in to confirm you're not a bot", which is common for live broadcasts, the same request is repeated once in the name of the connected account (`yt_signed_clients` in `config/rules.json`).

## Live Broadcasts
- `shorts_search` finds only Shorts, whose items have the type `short` and no channel.
- `live_home` is the page of broadcasts that YouTube recommends. It also has past and future ones; keep the items with `"live": true`.
- `live_search` finds only what is being broadcast now. `music_search_videos` searches the videos of YouTube Music, which include the stations of artists; keep the items with `"live": true`.
- Every feed item has `live`, read from the badge of YouTube (`yt_live_marks`). Titles are no evidence: "live" is also the name of concert recordings.
- `streams` lists every H.264 resolution of a YouTube video and its sounds (`itag`, `mime`, `codecs`, `bitrate`, `width`, `height`, `fps`, `init`, `index`, `url`). Picture and sound are separate files. Only `extract_video_url_alloc` and Android have it, because it is too long for a fixed buffer. Nobody checks these addresses before answering.
- `urlAudioHigh` is the same YouTube sound in Opus of high bitrate (WebM), or empty. Only `urlAudio` is checked before answering: if the server refuses the other one, go back to it, from the start of the file.
- `loudnessDb` is how many dB a YouTube sound is above the reference volume (0 = unknown). When positive, multiply the volume by `10^(-loudnessDb/20)`, as YouTube does: loud songs then stop distorting.
- A broadcast is extracted with `"format": "live"`. `urlAudio` is an HLS playlist that expires in a few hours: ask for it again then, and start at the live edge instead of position 0.

How a video is opened, client by client, is in [docs/YOUTUBE_ACCESS.md](docs/YOUTUBE_ACCESS.md).

## Update Strategy (Design Only)
`videourl` does **not** self-overwrite binaries at runtime. Host applications can query `get_version()` (library semver) and `get_rules_version()` / `update_rules_json()` to manage updates cleanly out-of-band. See [docs/UPDATE_STRATEGY.md](docs/UPDATE_STRATEGY.md).

## Security & Privacy
- All `extern "C"` boundaries catch panics and enforce strict response size limits.
- Never share `cookies.txt`, `SAPISID`, `SID`, or personal tokens in GitHub issues. See [SECURITY.md](SECURITY.md).

## References & Architectural Inspirations
- [yt-dlp](https://github.com/yt-dlp/yt-dlp) — multi-client YouTube rotation and cascade extraction strategies.
- [NewPipeExtractor](https://github.com/TeamNewPipe/NewPipeExtractor) — clean separation of `audio_only` and video streams.
- [cobalt](https://github.com/imputnet/cobalt) — minimal, structured direct media URL responses.
- [quickjs-ng](https://github.com/quickjs-ng/quickjs) — lightweight embedded JavaScript engine (`MIT`).
- [reqwest](https://github.com/seanmonstar/reqwest) & [rustls](https://github.com/rustls/rustls) — memory-safe TLS and HTTP/2 transport.

## Contributing
Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) before opening a Pull Request.

## License
Licensed under the **GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`)** — see [LICENSE](LICENSE). Embedded `quickjs-ng` is MIT-licensed ([third_party/quickjs/LICENSE](third_party/quickjs/LICENSE)).

## Disclaimer
This software is intended strictly for lawful personal media playback, interoperability research, and authorized access. Users are solely responsible for complying with applicable laws and platform Terms of Service.
