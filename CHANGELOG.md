# Changelog

All notable changes to this project will be documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
### Added
- Core Rust media extraction library (`cdylib` + `rlib`) with C-ABI (`include/videourl.h`) and Android JNI (`src/jni_android.rs`).
- Embedded `quickjs-ng` sandbox (`third_party/quickjs`) for YouTube `sig` and `n`-parameter challenges.
- Cookie-authenticated YouTube / YouTube Music feeds, search, and account actions.
- `get_version()` C-ABI export and decoupled update-check design (`docs/UPDATE_STRATEGY.md`).
- Community documentation (`README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `AGENTS.md`) and GitHub Actions CI.

### Fixed
- YouTube videos made for kids: the YouTube Kids client is asked when the first one refuses, and its refusals of ordinary videos are ignored (rules 2.5.0).

## [0.1.0-alpha] - 2026-12-23
### Added
- Initial public alpha release of `videourl`.
