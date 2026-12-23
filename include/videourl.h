#ifndef VIDEOURL_H
#define VIDEOURL_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Memory ownership rules:
 * - Functions returning `char*` allocate UTF-8 JSON/strings via `malloc()`.
 *   The caller MUST release them using `free_result(ptr)`.
 * - `get_version()` and `error_code_name()` return static read-only `const char*`
 *   strings that MUST NOT be freed.
 */

int32_t init(void);
void prewarm(void);
#ifdef _WIN32
void shutdown(void);
#else
void videourl_shutdown(void);
static inline void shutdown(void) { videourl_shutdown(); }
#endif

const char* get_version(void);
char* get_rules_version(void);
int32_t update_rules_json(const char* rules_json);

int32_t set_locale(const char* locale_tag);
int32_t set_user_agent(const char* user_agent);
int32_t set_config_path(const char* dir_path);
int32_t set_max_height(int32_t max_height);
int32_t set_yt_po_token(const char* po_token);

const char* error_code_name(int32_t code);

bool extract_video_url(const char* raw_url, char* out_buf, int32_t buf_len);
char* extract_video_url_alloc(const char* raw_url);

bool search_videos(
    const char* platform,
    const char* query,
    int32_t limit,
    const char* cursor,
    int32_t resolve_direct,
    char* out_buf,
    int32_t buf_len
);

int32_t set_cookies(const char* platform, const char* raw_cookies);
int32_t load_cookies_file(const char* file_path);
int32_t clear_cookies(const char* platform);
char* get_cookies(const char* platform);

char* yt_session_status(void);
char* yt_feed_alloc(const char* feed, const char* cursor);
char* yt_feed_query_alloc(const char* feed, const char* query, const char* cursor);
bool yt_feed(const char* feed, const char* cursor, char* out_buf, int32_t buf_len);
char* yt_mark_watched(const char* video_id, double pos_sec, double dur_sec);

char* yt_video_info(const char* video_id);
char* yt_comments(const char* video_id, const char* cursor);
char* yt_like(const char* video_id, const char* action);
char* yt_subscribe(const char* channel_id, int32_t subscribe);
char* yt_create_playlist(const char* title, const char* privacy, const char* description);
char* yt_playlist_add(const char* playlist_id, const char* video_id);
char* yt_comment(const char* video_id, const char* text);

void free_result(char* ptr);

#ifdef __cplusplus
}
#endif

#endif /* VIDEOURL_H */
