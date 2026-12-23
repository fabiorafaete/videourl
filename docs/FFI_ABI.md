# FFI / C-ABI Reference

See the canonical C header at [`include/videourl.h`](../include/videourl.h).

## Memory Ownership
- Functions returning `char*` (`extract_video_url_alloc`, `get_cookies`, `get_rules_version`, `yt_*`) allocate a NUL-terminated UTF-8 string via `malloc()`. Callers **must** release it with `free_result(ptr)`.
- `get_version()` and `error_code_name(code)` return static read-only `const char*` pointers. **Do not** pass them to `free_result()`.
- Buffer-based functions (`extract_video_url`, `search_videos`, `yt_feed`) write into a caller-provided buffer and return `false` with `errorCode = 17` (`ERR_BUFFER_TOO_SMALL`) if `buf_len` is insufficient.

## Error Codes (`0..18`)
| Code | Name | Meaning |
|---:|---|---|
| 0 | `OK` | Success |
| 1 | `ERR_INVALID_URL` | Empty, malformed, or unsupported URL scheme |
| 2 | `ERR_UNSUPPORTED_PLATFORM` | Unsupported platform or feed |
| 3 | `ERR_NO_INTERNET` | DNS or network connectivity failure |
| 4 | `ERR_NETWORK_TIMEOUT` | Connection or read timeout |
| 5 | `ERR_SSL_TLS` | TLS/SSL handshake or certificate failure |
| 6 | `ERR_CONNECTION_RESET` | Connection closed unexpectedly |
| 7 | `ERR_HTTP_FORBIDDEN` | HTTP 403 / anti-bot rejection |
| 8 | `ERR_HTTP_NOT_FOUND` | HTTP 404 / 410 media removed |
| 9 | `ERR_RATE_LIMITED` | HTTP 429 rate limit (`retryAfterSec` provided) |
| 10 | `ERR_LOGIN_REQUIRED` | Private/auth content or invalid cookies |
| 11 | `ERR_AGE_OR_GEO_RESTRICTED` | Age or regional restriction |
| 12 | `ERR_CAPTCHA_REQUIRED` | Challenge/CAPTCHA required |
| 13 | `ERR_LIVE_NOT_SUPPORTED` | Live stream not supported |
| 14 | `ERR_NO_MEDIA_FOUND` | Page loaded with no playable media |
| 15 | `ERR_PARSE_FAILED` | Upstream layout/JSON changed |
| 16 | `ERR_RESPONSE_TOO_LARGE` | Response exceeded safe memory cap |
| 17 | `ERR_BUFFER_TOO_SMALL` | Caller output buffer too small |
| 18 | `ERR_INTERNAL` | Unexpected internal error |
