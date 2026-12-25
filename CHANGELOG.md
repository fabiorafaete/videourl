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
- `urlAudioHigh` in the extraction result of YouTube: the same sound in Opus of high bitrate, with clearer treble than the
  AAC of `urlAudio`. Empty when there is none.
- `streams` in the answer of `extract_video_url_alloc` and of the Android function: every H.264 resolution of a YouTube video
  and its sounds, with the ranges that a DASH player needs. `extract_video_url`, with the buffer of the caller, does not have it.
- `loudnessDb` in the extraction result of YouTube: how many dB the sound is above the reference volume. A player can turn
  loud songs down by it, as YouTube does. 0 when unknown.
- The new `live_home` feed: the page of broadcasts that YouTube recommends (rules 2.10.0). Its way of marking what is on
  now is understood, and a broadcast that people are still waiting for is not `live`.
- The new `shorts_search` feed, which only finds Shorts (rules 2.9.0).
- Live broadcasts in the feeds (rules 2.6.0).
  - Every item has the `live` field, read from the badge of YouTube and never from the title. A live item has no `duration`.
  - The new `live_search` feed only finds what is being broadcast now.
  - The new `music_search_videos` feed searches the videos of YouTube Music, where artists keep their stations.

### Fixed
- When YouTube did not offer the usual AAC, the 50 kbps one was chosen over Opus of 150 kbps. The sound that YouTube
  compresses (`isDrc`) no longer wins over the original either.
- Android: a panic in any JNI function aborted the app. It now returns the usual error JSON, or -1.
- Comments, new playlists and playlist additions could be sent twice when the answer was lost. They are now sent once.
- `ERR_RATE_LIMITED` and `retryAfterSec` were lost in feeds, which reported HTTP 429 as `ERR_PARSE_FAILED`.
- `set_max_height` and `set_locale` had no effect on videos already in the cache.
- YouTube Music search results had no `thumbnail`.
- After changing the config directory, a leftover ETag could keep the embedded rules from ever being updated.
- Concurrent writes of the same cache file could publish mixed content.
- Old `player_*.json` files are removed from the config directory after 7 days.
- A response body that stalls is reported as `ERR_NETWORK_TIMEOUT` and no longer requested twice.
- The signed `WEB` client sent different versions in the header and in the body.
- A YouTube song could take more than 10 seconds and then fail with "media url refused by server".
  - Cause: a media server that did not answer the check in time was taken as a refusal. Good addresses were thrown away and every other client waited for the same server.
  - Solution: only a real refusal condemns the address. Without an answer it is returned, as the other platforms already did, and the player connects again.
- Live broadcasts, and sometimes songs, failed with "sign in to confirm you're not a bot" (rules 2.7.0).
  - Cause: YouTube asks some networks for a login, mostly for broadcasts. Every client of `yt_clients` is anonymous, so all of them were refused, even with an account connected through `set_cookies`.
  - Solution: after that refusal, and only then, the clients of `yt_signed_clients` ask in the name of the connected account. Without an account the answer is still `ERR_LOGIN_REQUIRED`.
  - Web clients send broadcasts with the `n` challenge in the path of the manifest, now solved, and without separate sound: the lightest variant with AAC-LC sound is chosen.
- A live manifest that does not open is no longer returned as a success.
- YouTube videos made for kids failed with "video not available" (rules 2.5.0).
  - Cause: YouTube refuses these videos to `VISIONOS` and `ANDROID_VR`, the first two clients of `yt_clients`. Two refusals are taken as "the video does not exist", so the search ended before a client that could play them.
  - Solution: the new `ANDROID_KIDS` client is always the second one asked, on every `ytl_alt` attempt. It is marked `kids_only`: it refuses ordinary videos by design, so its refusal counts neither against the video nor against the health of the client.
- `search_videos` answers always have the `retryable` field, and an internal panic returns the search format instead of the extraction one.
- `include/videourl.h` declares `shutdown()` outside Windows through `videourl_shutdown()`, the name the library exports there.
- The `mini_player` example no longer breaks `cargo test` outside Windows, where it could not find `kernel32`.

## [0.1.0-alpha] - 2026-12-23
### Added
- Initial public alpha release of `videourl`.
