# Hosting `rules.json` on Cloudflare Pages

`videourl` supports non-blocking, ETag-cached (`HTTP 304`) rule updates from any HTTPS URL configured in `rules_update_url`.

## Recommended Setup (Free, Unlimited Bandwidth)
1. Push this repository to GitHub.
2. In the **Cloudflare Dashboard** → **Workers & Pages** → **Create** → **Pages** → **Connect to Git**, select this repository.
3. Configure the build settings:
   - **Framework preset:** `None`
   - **Build command:** `mkdir -p pages && cp config/rules.json pages/rules.json`
   - **Build output directory:** `pages`
4. Deploy! Cloudflare will serve your rules at:
   `https://<your-project>.pages.dev/rules.json`
   with the headers defined in `pages/_headers` (`Content-Type: application/json`, 5-minute edge cache, CORS, and automatic `ETag` support).
5. Put that HTTPS URL into `"rules_update_url"` in `config/rules.json` and push — every future update to `config/rules.json` will deploy automatically within seconds.
