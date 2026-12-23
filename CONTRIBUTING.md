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

## Pull Request Checklist
- Keep all code comments, docstrings, error messages, and commit messages in **English**.
- Follow [Conventional Commits](https://www.conventionalcommits.org/) (e.g., `feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `ci:`).
- Ensure `cargo fmt --check`, `cargo clippy --all-targets`, and `cargo test` pass.
- Do not introduce heavy external runtime dependencies (e.g., Chromium, Node.js, Python).
- Never commit cookies, session tokens, `.dll`/`.so` binaries, or personal credentials.
