# How a YouTube Video Is Opened

`src/extractors/youtube/mod.rs` asks YouTube in the name of several clients until one gives an address that really opens.
The clients and their order are data, in `config/rules.json`, so that a change of YouTube can be answered without a new
library. `pages/rules.json` is the published copy and must stay identical. Raise `version` whenever they change.

## Order
1. **The account, if it was needed in the last 10 minutes** (`account.rs`). A new refusal would only waste time.
2. **`yt_clients`, all anonymous.** The first ones need no challenge and are the fastest.
   - `depends_on_visitor`: a refusal is blamed on the visitor id, and another one is drawn.
   - `kids_only`: `ANDROID_KIDS`, for videos made for kids. It is always the second, and its refusal proves nothing.
   - `ciphered`: the addresses need the script of the player (`player_script.rs`, `cipher.rs`).
   - Two clients saying that the video does not exist end the search.
3. **`yt_signed_clients`, with the connected account.** Only after "sign in to confirm you're not a bot", once per video,
   and only if `set_cookies` received a whole session. The cookies are sent to `www.youtube.com` and nowhere else.
4. **The page of the video**, as a last resort.

## Live Broadcasts
- `videoDetails.isLive` makes the result `"format": "live"`. Only an HLS manifest serves; a client without one is skipped.
- The manifest is read before answering. If it does not open, the next client is asked.
- `urlAudio` is the separate sound, when it exists. Web clients do not have it: the lightest variant with AAC-LC is used.
- Web clients protect the manifest with `/n/VALUE/` in the path, solved with the script of the player.
- The address expires in about 6 hours. The server keeps from 30 seconds to 1 hour of the past, depending on the channel:
  position 0 is the oldest moment, not the present.

## Feeds Used for Live
| Feed | What it finds |
|---|---|
| `shorts_search` | Only Shorts (the "Shorts" filter) |
| `live_home` | The page of broadcasts that YouTube recommends, with past and future ones: keep the items with `live` |
| `live_search` | Everything being broadcast on YouTube now (the "Live" filter) |
| `music_search_videos` | Videos of YouTube Music, with the stations of artists; keep the items with `live` |

`yt_live_marks` lists the badges that mean "being broadcast now".

## When Broadcasts Stop Opening
Many requests in a row from one network make YouTube ask for a login everywhere. Check with one request, wait, and do not
repeat: insisting makes it last longer. Then compare clients on one video before changing the rules.
