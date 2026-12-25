# Contributing to `videourl`

Thank you for considering contributing to `videourl`!

## Development Setup
1. Install the latest stable Rust toolchain via [rustup](https://rustup.rs/).
2. Ensure a C compiler (`gcc` / MinGW-w64 on Windows, `cc` on Linux/macOS) is available to compile `third_party/quickjs/`.
3. Run the test suite:
   ```bash
   cargo test
   ```

## Building Targets
- **Windows DLL:** See [docs/BUILD_WINDOWS.md](docs/BUILD_WINDOWS.md).
- **Android `.so`:** See [docs/BUILD_ANDROID.md](docs/BUILD_ANDROID.md).

## Where Code Goes
- **Core** (`src/extractors/`, `http_client.rs`, `feeds.rs`, ...): safe Rust, no FFI or JNI types.
- **C-ABI** (`src/lib.rs`, mirrored in `include/videourl.h`) and **JNI** (`src/jni_android.rs`): only convert arguments and results. Every entry point catches panics (`guarded`), and strings returned to C are released with `free_result`.

## Pull Request Checklist
- Keep all code comments, docstrings, error messages, and commit messages in **English**.
- Follow [Conventional Commits](https://www.conventionalcommits.org/) (e.g., `feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `ci:`).
- Ensure `cargo fmt --check`, `cargo clippy --all-targets`, and `cargo test` pass.
- Add an offline test for every new function or fix. Tests that need the network are marked `#[ignore = "uses network"]`.
- If you touch `src/jni_android.rs` or anything it calls, also run `cargo ndk -t arm64-v8a check`: desktop builds skip that file.
- Do not introduce heavy external runtime dependencies (e.g., Chromium, Node.js, Python).
- Never commit cookies, session tokens, `.dll`/`.so` binaries, or personal credentials.
