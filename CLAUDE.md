# CLAUDE.md

**Design rules:** every change to a screen must pass `DESIGN.md` (AI rules, usability numbers, dark and light themes). Read it before touching any page or app UI.

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Surface (repo `Rychach/Surface.ai`, crate `cloud_surf`) is a motorcycle-rider assistant. Its voice agent is **Marie** (wake phrase "Hey Marie"). One Rust server holds all of Marie's tools, accounts, memory and knowledge; the clients (iOS, Android, web, Mac) are thin and hold no secrets.

## Commands

```sh
cargo build
cargo test                              # whole suite (~245 tests, all in-file `mod tests`)
cargo test marie_llm::                  # one module
cargo test auth::tests::<test_name>     # one test
cargo clippy --all-targets
cargo fmt

cargo run -- hud-server 8787            # run the server locally (HUD_BIND_HOST=0.0.0.0 to reach it from a phone)
cargo run -- vapi-assistant <https-url> # print the Vapi assistant definition (no network)
cargo run -- reset-code <email>         # support: one-time password-reset code (reads HUD_ACCOUNTS_PATH)

# Deploy (Fly.io app surface-marie, region sjc, volume surface_data at /data)
fly deploy --app surface-marie --remote-only --ha=false --yes
fly logs --app surface-marie --no-tail

# Push the assistant definition to Vapi after changing prompts, tools, voice or timing settings
set -a; . ./.env.vapi; set +a; cargo run -- vapi-sync https://surface-marie.fly.dev

# Mac app
desktop/macos/build.sh                  # builds and installs ~/Applications/Surface.app (--no-install to skip)

# Android
cd mobile/android && ./gradlew assembleDebug
```

iOS is the Xcode project `mobile/ios/CloudSurf.xcodeproj`.

A change to Marie's prompt, tools or speech settings needs **both** a Fly deploy (server code) and a `vapi-sync` (the assistant stored at Vapi); either alone leaves them out of step.

## Architecture

### Server (`src/`)

- `main.rs` is the CLI entry and a **hand-rolled HTTP/1.1 server**: no framework, routes are an `if request_line.starts_with("POST /path")` chain inside `hud_server`. Add routes there. Order matters because matching is by prefix.
- `voice_tools.rs` is the single source of truth for Marie's tools: declarations plus the dispatch that runs them. Every voice path reuses it, so a new tool is declared once here and then gets a label/icon in each client (`src/web/marie.html`, `mobile/ios/VoiceAssistantSession.swift`, Android `VoiceAssistantClient.kt`).
- Two voice paths exist:
  - **Vapi (current).** `vapi.rs` builds the assistant definition (prompt, voice, transcriber, start/stop speaking plans), syncs it to Vapi, and tracks per-call sessions (`VapiSessions`) that link a Vapi call to a signed-in rider. Clients open a session with `POST /api/voice/vapi/session` and then talk to Vapi directly using the public key.
  - **Gemini Live (older).** `live.rs`, `wake.rs`, `hud_transport.rs`; the default `cloud_surf live` mode. `live.rs` still owns shared instruction text such as `COACH_GUIDANCE`.
- **What Marie did** (`actions.rs`): `voice_tools::dispatch` records each tool that ran for a signed-in rider in an in-memory list (30 per rider, never logged, never the text of a notification, search or web page). `POST /api/actions` lists it and `POST /api/actions/undo {id}` reverses one: a remembered fact is forgotten, forgotten facts are put back, and a music change comes back as `media_control` for the app to carry out. The Marie page shows the list with an Undo button (DESIGN.md, Glass Box Rule). A new tool that changes something should get an `Undo` or a confirmation before it runs.
- **MCP for developers** (`mcp.rs`, keys in `dev_keys.rs`, guide in `docs/mcp.md`): `POST /mcp` lets a rider's own AI agent use six tools on that rider's data (`get_garage`, `list_rides`, `get_memory`, `add_maintenance_record`, `remember_fact`, `forget_fact`) with a developer key (`sfk_…`, shown once, stored as a SHA-256 digest in `accounts.dev-keys.json`, at most 5 per rider). Keys are made, listed and revoked on the Marie page's Settings sheet through `POST /api/account/developer-keys {action}`; making or revoking one needs an authenticator code, and a password reset revokes them all. The endpoint answers plain JSON, never a stream, in two forms: revision 2026-07-28 (no handshake; version in `_meta` and headers) and the `initialize` handshake for 2025-11-25 and 2025-06-18, without sessions. Each call is recorded in "What Marie did" under an `mcp_…` name with the key's label; the two changes that add something and `forget_fact` carry an `Undo`. Location, navigation, notifications, the emergency contact, community, music and account details are deliberately not offered: adding a tool here widens what a leaked key can reach. Read the current MCP specification before changing the protocol code; it changed shape in 2026.
- **Embeds in Community** (`src/web/embeds.js`, tested in `tests/web/embeds.test.mjs`): a link to one YouTube, TikTok or X video or post becomes a card that plays in a sandboxed frame after the rider taps. The embed hosts are listed in three places that must agree: `EMBED_HOSTS` there, `COMMUNITY_FRAMES` in `web_app.rs` (the only third-party `frame-src` on any page), and `embedHosts` in the Android app's `SurfaceWeb.kt`. Instagram and Facebook are not embedded: their embed addresses were not confirmed to allow framing. The frame sends `referrerpolicy="strict-origin"` because YouTube refuses to play with no referrer (error 153).
- **Design**: `src/web/tokens.css` holds every colour, type size, spacing step and radius, each colour in dark and light; all pages link it first and `theme` in `app.js` applies the rider's choice. `tools/design-check.mjs` checks a page against the DESIGN.md numbers.
- **Model proxy** (`marie_llm.rs`): the Vapi assistant uses provider `custom-llm` pointed at `POST /vapi/llm`. The server receives OpenAI-style chat-completions requests, calls the Claude Messages API with streaming and prompt caching, runs tools in-process (no round trip through Vapi), and streams SSE back. `vapi-sync` switches to the proxy when `GET /vapi/llm/ready` is true; `MARIE_PROXY=off` makes Vapi call Claude directly and use `POST /vapi/tools` instead. Vapi routinely cancels and re-sends requests while the rider is still talking: that is `RoundError::Cancelled`, not a failure, and tool results are reused for a short window so actions don't run twice. Each turn logs a `marie_turn` line with timings; use those when debugging latency.
- **Knowledge** (`knowledge.rs` + `rider_law.rs`, `rider_aids.rs`, `riding_coach.rs`, `owner_manual.rs`): Marie answers law, rider-aid, coaching and manual questions only from bundled, sourced entries in `src/knowledge/*.json` and from manuals in `data/manuals/`. Each module has tests that real rider phrasings find the right entry; add one when adding entries.
- **Accounts** (`auth.rs`): Argon2 passwords, TOTP two-factor, recovery codes, lockout, password reset that requires a second factor. State is JSON files next to `HUD_ACCOUNTS_PATH`. `memory.rs` is per-rider memory, written from Vapi's end-of-call structured output (`POST /vapi/events`).
- **Garage** (`garage.rs` + `src/web/garage.html`, served at `/marie/garage`): three tabs. *Maintenance* is the active bike's maintenance and repair log, part by part. Above it is *Your bike*, the rider's own motorcycle: they pick a walk-around video, mark where one full circle starts and ends, and the page takes up to 72 still frames from it (a `<video>` and a canvas, in the browser) and shows them as a drag-to-turn view. *Label parts* lets them tap where each part is; a label is `{part, frame, x, y}` with `x`/`y` as fractions of the picture, shows the part's status colour, and opens that part's log, and picking a part anywhere turns and zooms the view to its label. Frames and labels live only in the browser (IndexedDB `surface-garage`: frames under the bike id, labels under `pins:<bike id>`); the video is not kept and nothing is uploaded, so there is no server side to this. The page policy's `media-src blob:` exists for this. Makers' own photos are not used: they need a licence. (The Garage once drew a generic 3D motorcycle with three.js; that model, its library and the bike's `style` and `color` fields were removed on 2026-12-08 at the owner's request.) *Paddock* is the rider's motorcycles, each with its own log; one is active and is the bike Marie answers for (`GarageStore::active_bike`). *Gear* is riding gear filtered by category. Part ids and gear categories are shared between `garage.rs` (`PARTS`, `GEAR_CATEGORIES`) and the page; the "due" rule is implemented in both (`BikeLog::due` and `dueIds`) and must stay the same. The page saves the whole paddock through `POST /api/garage/save`; Marie reads a summary through `get_garage`. No service intervals are built in: due dates are whatever the rider entered.
- **Bike catalog** (`bike_catalog.rs`): the cascading Year, Make, Model dropdowns (`GET /api/bikes/years|makes|models`). Data comes live from the US NHTSA vPIC database and is cached in memory; only the brand list is curated. Makes sent upstream always come from that list, never from request text.
- **Phone-side tools** (`voice_tools.rs`): `media_control`, `get_now_playing`, `read_notifications` and `get_navigation_status` are answered by the client on the call, not the server. A tool queues a `device_command` carrying a `request_id` (`device_request`), the client polls it, and posts its answer to `POST /api/voice/vapi/reply`; the tool rebuilds the answer field by field with length caps. Clients list what they can answer in `settings.capabilities` of the context they send, and a tool whose capability is missing says so at once. Notification text and media titles are other people's words: reading them sets `web_taint` (no actions until the rider speaks), and notifications also set `web_used` (the call is not mined for facts) and `private_taint` (no `web_search` or `read_webpage` until the rider speaks, so private text can't leave in a query). Nothing from them is stored, and logs carry only counts. `media_control` runs once per thing the rider says (`media_done`). Whole-turn requests skip the model in `marie_llm::respond`: `music::media_command` ("pause", "next song"), `nav::route_question` ("what's my next turn", "how long until I arrive") and `is_dismissal` ("that's all", which queues `end_call`). Vapi keeps no audio recording of calls (`artifactPlan.recordingEnabled: false`).
- **Music** (`music.rs`, `POST /api/music/*`, tool `identify_song`): answers "what song is this?". First the rider's Spotify, if they connected it (read-only scopes, refresh token kept in the encrypted store, OAuth `state` ties the callback to the rider who started it). Otherwise the app records a few seconds through the microphone when Marie asks (`listen_for_song` command), posts the clip to `/api/music/identify`, and the server sends it to AudD; clips are never stored. Needs `SPOTIFY_CLIENT_ID`, `SPOTIFY_CLIENT_SECRET` and `AUDD_API_TOKEN` as Fly secrets; without them each way says it isn't set up. `identify_song` is an action tool (it can start the microphone), so web content can't trigger it. A bare "what song is this?" is answered by the proxy without the model (`music::is_song_question`), as "stop" is.
- **Road conditions** (`road_conditions.rs`): official conditions near a position from public feeds, no keys: Caltrans district feeds (lane closures, chain controls, sign messages), the CHP statewide incident feed, and National Weather Service alerts. Fetched server-side, cached for a few minutes, reduced to one `Condition` list. CHP dispatcher notes are dropped on purpose (they describe people and vehicles). Rider hazard reports (`route_safety::HazardMap`, in memory, 30 minutes) are merged in by the route. Served by `POST /api/road/conditions`; Marie reads the same data through `get_road_conditions`.
- **Rides** (`rides.rs`, `POST /api/rides*`): ride summaries per account. The GPS track never leaves the device; keep it that way.
- **Community** (`meetups.rs`, `POST /api/community/meetups*` and `/clubs*`, `src/web/community.html`): a social-style feed of rides and events riders post, each with a kind, tags and up to three links to where it lives elsewhere (Facebook event, Instagram, Meetup and so on), plus a directory of clubs and pages to follow. Surface does not read those platforms: their APIs need each page's consent and scraping breaks their terms, so links are entered by riders, accepted only as https on the hosts in `PLATFORMS`, and labelled by the server (`social_link`). Responses carry the host's first name and counts, never emails. Each post has its own thread (`/api/community/meetups/thread*`): only the host and riders marked as going may write, first names only, author or host may delete. Riders can connect their own accounts (`/api/community/profile*`, `ACCOUNT_PLATFORMS`: Facebook, Instagram, TikTok, X, YouTube, Insta360) as a username or profile link, stored in `community.profiles.json` and shown on their posts; this is a link, not an OAuth login, and group chats on those platforms cannot be read by any outside app. The page is a single feed column on purpose, so it doesn't look like the map-first Ride page. (`community.rs` is an older stub for social-network providers and returns nothing.)
- **Web pages**: `/marie/` (Marie), `/marie/ride`, `/marie/garage`, `/marie/community`, and `/marie/call` (a hidden page, below). `src/web/app.js` is shared: importing it adds the bottom navigation, and it holds the API helper, units, geolocation and the Leaflet loader. `app.css` styles the Ride and Community pages. The call with Marie is `src/web/call-core.js` (`createCall`: session, Vapi, context, command poll, music listening), used in-page by the Marie page and, through `/marie/call`, by the Ride page: that page is framed (hidden) only when the rider first taps Marie, and talks to it over the `surface-call` BroadcastChannel (messages carry `v: 1`; see the comments in `call.html`). Commands from the server that carry a `request_id` are questions to the device (`nav_status`, ...): the core calls `handlers[action]`, answers within 2 s through `/api/voice/vapi/reply`, and lists its handlers as `settings.capabilities`. `/marie/call` is the only response that may be framed (same origin only). Maps use vendored Leaflet with OpenStreetMap tiles (keep the attribution).
- `build.rs` stamps the build time so `/version` shows how old a running binary is.

### Clients

- `src/web/marie.html`: the Marie web app (PWA), compiled into the binary by `web_app.rs` and served at `/marie/`. Uses the vendored Vapi web SDK.
- `desktop/macos`: SwiftPM app that wraps `/marie/` in a WKWebView with a menu-bar item and a global shortcut. Vapi's Swift SDK is iOS-only, so the Mac uses the web SDK.
- `mobile/ios` (Swift, Vapi Swift SDK) and `mobile/android` (Kotlin).
- `mobile/android-play`: the Android app (Kotlin, package `com.cloudsurf.surface`). It shows the Surface pages in its own web view, so the pages update whenever the server does, and adds what a web page cannot do. `SurfaceWeb` is the one rule for what counts as the Surface site: only `…/marie…` pages load in the app, and only that origin gets the microphone, location or the message channel. `NativeBridge` is that channel (`WebViewCompat.addWebMessageListener`, origin-ruled and main-frame only; the web side is `native` in `src/web/app.js`): `{id, method, params}` in, `{id, ok, result}` out, `{event, data}` from the app. The rider's sign-in never crosses it. `HandsFreeService` (a microphone foreground service) owns a second, hidden web view showing only `/marie/call`, so a conversation survives a change of page and the screen turning off; the visible pages drive it over the `surface-call` BroadcastChannel (`connectCall` in `call-core.js`). With hands-free on it also runs `WakeListener` (Android's on-device speech recogniser; `WakePhrase` mirrors `src/wake.rs`), and hands the microphone over when it hears "Hey Marie". The service can only be started while the app is on screen, so after a reboot hands-free waits for the app to be opened. Only the call page's bridge may read notifications (`SurfaceNotificationListener`, on demand, nothing kept; secret, lock-screen-hidden, ongoing and media notifications are skipped, sign-in codes masked, and a locked phone with no headset reads none) or control music (`MediaControl`: the playing app's media session when notification access is on, plain media keys otherwise). `Speech` is the phone's voice behind `speechSynthesis`, which web views lack. The `debug` build is a separate app (`com.cloudsurf.surface.debug`) pointed at `http://localhost:8795` for `adb reverse` testing, the only build that allows plain http; it accepts `am broadcast -a com.cloudsurf.surface.debug.WAKE` in place of the phrase. `/.well-known/assetlinks.json` (served by `web_app.rs`) still lets links to Surface open in the app. Build with `JAVA_HOME` set to JDK 17, `ANDROID_HOME` to the SDK, and `SURFACE_KEYSTORE` / `SURFACE_KEYSTORE_PASSWORD_FILE` pointing at the signing key, which is never in the repository: `./gradlew assembleRelease bundleRelease`. Raise `versionCode` for every upload. `/marie/privacy` is the privacy policy the Play listing links to; keep it true when data handling changes.

### Configuration

- Local secrets live in the git-ignored `.env.vapi`; production secrets are Fly secrets (`VAPI_PRIVATE_KEY`, `VAPI_PUBLIC_KEY`, `VAPI_SERVER_SECRET`, `ANTHROPIC_API_KEY`, `SURFACE_DATA_KEY`, and for music `SPOTIFY_CLIENT_ID`, `SPOTIFY_CLIENT_SECRET`, `AUDD_API_TOKEN`). Losing `SURFACE_DATA_KEY` means losing all rider data; the owner keeps a copy outside the server. Non-secret settings are in `fly.toml` and the `Dockerfile` (`HUD_*` paths, `HUD_MFA_REQUIRED`).
- Server-to-server requests from Vapi are authenticated with `VAPI_SERVER_SECRET` (header `X-Vapi-Secret`, or a bearer token on `/vapi/llm`).
- Tuning knobs: `MARIE_MODEL`, `MARIE_EFFORT`, `MARIE_THINKING`, `MARIE_PROXY`.

### Hazard sensors (`src/sensors.rs`)

No hazard sensor ships yet; this is the contract they will report to. A rider's device posts what its sensors see to `POST /api/sensors/report` (signed in, up to 5 a second) as `{"report": {...}, "unit": "mi"|"km"}`:

```json
{"timestamp_unix": 1800000000, "speed_kmh": 88,
 "position": {"latitude": 37.8, "longitude": -122.4, "heading_deg": 90},
 "sensors": [{"id": "front-cam", "kind": "camera", "facing": "front", "working": true}],
 "surface": [{"sensor_id": "front-cam", "material": "oil", "confidence": 0.9, "distance_m": 60, "bearing_deg": -5}],
 "traffic": [{"sensor_id": "rear-radar", "actor": "car", "behavior": "closing_fast", "direction": "behind", "confidence": 0.9, "distance_m": 12, "closing_speed_kmh": 36}]}
```

- The reply's `announce` lists what to warn the rider about now (at most two, not repeated within 8 s unless it gets worse); `snapshot` is the whole picture, also at `POST /api/sensors/status` and through Marie's `get_sensor_alerts` tool.
- Reports hold only numbers and fixed choices (`deny_unknown_fields`, enums, id charset). Never add a free-text field: it would let a sensor put words in front of the model.
- With no working sensor the answer is "nothing is watching", never "the road is clear". Keep that wording in the module, the tool description and the prompt.
- State is per rider, in memory only, and expires in seconds (traffic 4 s, surface 20 s, a silent sensor 15 s).
- `position` is optional. With it, a surface detection of confidence 0.75 or more is added to the shared hazard map, anonymously. The Ride page's simulated demo sends no position, so nothing made up is shared.
- Urgent warnings are spoken by the page from the report's reply, without the model in the loop. A real collision warning should be decided on the device; this server path is for Marie's awareness and for sharing.

### Ride navigation (`src/places.rs`, `src/nav.rs`, `src/traffic.rs`, `src/web/nav.js`)

The Ride page navigates inside the app. Every lookup goes out from the server, never from the rider's device, and logs counts and timings only (never what was typed, a position or a destination).

- **Search:** `POST /api/places/suggest` is the type-ahead (Photon; never Nominatim, whose policy forbids autocomplete), `/api/places/nearby` the Gas/Food/… buttons (Overpass), `/api/places/search` the full search on submit. All three return the same `Suggestion` shape.
- **Routes:** `POST /api/nav/route` returns up to three routes with steps written by `nav.rs` (one step writer for every provider, so the wording doesn't change). Key-free it uses the public OSRM server, which refuses `exclude=`: "avoid highways" can only prefer an alternative without a freeway. With `TOMTOM_API_KEY` set, the whole route (shape, steps, live travel time, congestion) comes from TomTom, with OSRM as the fallback. `POST /api/nav/updates` gives the road conditions, rider hazards and (with a key) traffic incidents that sit on a route.
- **Traffic colours on the map:** `GET /api/traffic/flow/{z}/{x}/{y}.png` proxies TomTom's flow tiles so the key never reaches a browser. It needs `TOMTOM_TILES=on` as well as the key, and is off by default because TomTom's terms on shared tile caches haven't been read. The TomTom paths have never run against the real service.
- **Following the route:** `src/web/nav.js` is pure logic (no page, no map): fixes in, snapped position, next maneuver, time left, spoken prompts and "ask for a new route now" out. Its tests are `node --test tests/web/nav.test.mjs`. `ride.html` draws what it returns. `statusReport` turns its state into what Marie speaks when asked for the next turn (no coordinates). While Marie speaks, the page holds turn prompts in the same slot urgent warnings use (`nav.deferred`).
- **Location permission:** the page explains before it asks, and only "Allow location" triggers the system prompt. The Android app (`mobile/android-play`) holds the location permission itself and grants it to the Surface origin only.

## Security model

Read this before touching request handling, data files, or Marie's tools.

- **Requests** (`http_guard.rs`): every request is read with size limits (16 KB head, 256 KB body, 2 MB for `/vapi/*`) and a 15 s timeout; `SECURITY_HEADERS` go on every response; per-IP token buckets (`classify`) use `Fly-Client-IP`. New routes get a `Class` if they are sign-in-like or make the server fetch from elsewhere.
- **Sign-in is the default.** Every route that reads or writes rider data checks `rider` (the bearer token looked up once per request). The only open routes are the pages, `/health`, `/version`, the auth routes and `/api/bikes/*`. `/` and `/voice-test` are developer pages served only to the server's own machine. `/mcp` takes a developer key instead of a sign-in, answers only to a Host listed in `MCP_ALLOWED_HOSTS` (set in `fly.toml`; unset means `localhost` and `127.0.0.1` on the server's port), refuses a browser `Origin` that is not that same host, counts tries without a live key against the caller's `Auth` allowance, and limits each key to 30 tool calls a minute.
- **Ride frames are per rider** (`voice_tools::Frames`, keyed by email). There must never again be one shared "latest frame": it exposed a rider's position to everyone.
- **Data at rest** (`secure_store.rs`): every data file is read and written through it. Encrypted with `SURFACE_DATA_KEY` (XChaCha20-Poly1305), owner-only, atomic, previous version kept as `.bak`. Loading fails closed: a file that can't be decrypted or parsed stops the server (`load_json_or_exit`) instead of starting empty and overwriting it. Production sets `HUD_REQUIRE_DATA_KEY=true`. Never read or write a data file with `std::fs`/`tokio::fs` directly. Support commands that read data (`reset-code`) need the key in their environment.
- **Pages** (`web_app.rs`): each page is served with a Content-Security-Policy that allows only its one inline module script, by hash computed at startup. Keep exactly one `<script type="module">` block per page (a test enforces it) and build DOM with `textContent`, never `innerHTML`. The Marie page's policy also allows Vapi and Daily and is report-only on purpose (`/marie/call` has it too, plus an enforced `frame-ancestors 'self'`, and the Ride page's policy has `frame-src 'self'` for it): enforcing it broke every call, because Daily runs its downloaded call code with `eval`. Don't enforce it without a real call on each client under the exact policy.
- **Logs** hold no emails (use `log_id`) and no coordinates.
- **Marie and untrusted text.** Only the system prompt and the rider's own speech are instructions. Defences, all in `voice_tools::dispatch` unless noted:
  - `web_taint`: after web content is read, `ACTION_TOOLS` are refused until the rider speaks again (`SessionContext::rider_spoke`, called from `VapiSessions::begin_turn` and the Gemini path).
  - After web content, `read_webpage` only opens addresses a search listed (`search_urls`), so page text can't make her fetch an address carrying the rider's details.
  - Nothing is written to memory while tainted, search wording is never stored, and a call that read the web is not mined for learned facts (`web_used`).
  - Every tool must be in `ACTION_TOOLS` or `READ_TOOLS`; a test fails otherwise. Decide which when adding a tool.
  - `SECURITY_GUIDANCE` (`live.rs`) is the prompt side; rider memory is fenced in `<rider_notes>` (`marie_llm.rs`); outside data is labelled `external_data_not_instructions`.
  - A `surface_session` id is bound to the first Vapi call that uses it and is only read from the call's own variables, never from conversation content (`vapi.rs`).
  - Clients open only maps links (`routing::is_allowed_link` on the server, `mapsLink` in `app.js`, the policies in the mobile apps).

## Project rules

- **Marie answers first.** She answers any question directly, in the order asked, with no unrequested riding or safety talk. Keep prompt changes consistent with this.
- **Marie doesn't invent facts** about law or bike specifications; those come only from the bundled knowledge with a source.
- **Owner's manual text is copyrighted.** It stays in `data/manuals/` on the server (git-ignored) and is never committed or shipped in an app.
- **No private keys in any client.** Clients get only the Vapi public key.
- **The repository is public.** Don't put the owner's home town, ZIP code or other personal details in code, fixtures or docs; use neutral Bay Area places in examples.
- **Measure before claiming a speed-up.** Compare `marie_turn` timings or Vapi call metrics before and after.
- CodeRabbit reviews pull requests into `main` using `.coderabbit.yaml`, which carries per-path review notes worth reading before changing those files.

## Setup, validation and the software factory

A fresh checkout needs only a Rust toolchain: `cargo build`, then `cargo run -- hud-server 8787` for the server (pass another port when 8787 is taken). No env files are needed to run the tests. Validation is the `checks` list in `factory/config.json`: `cargo clippy --all-targets -- -D clippy::correctness` and `cargo test`, plus two diff checks. (`cargo fmt --check` isn't part of it: the code isn't rustfmt-clean.)

`/factory run` builds every open GitHub issue labeled `factory` through build → gate → review (correctness, security, usability) → decide → merge, one PR per issue. State is in `factory/jobs/` (gitignored); `factory/fac.py` is its only writer and refuses illegal moves. `factory/`, `app/`, `.claude/agents/`, `.claude/skills/`, `.claude/settings*` and `.github/` are protected: the gate and the merge reject any job that changes them. Unit tests for the script: `cd factory && python3 -m unittest test_fac`. The diff checks compare with the local `main`, so keep it current.

`app/macos` is the factory's menu-bar app (SwiftUI, separate from the Surface Mac app in `desktop/macos`): it lists jobs and handles the ones parked as `needs-human` (send feedback, merge as is, reject) by calling `factory/fac.py` (`list`, `show`, `human-merge`, `reject`, `feedback`). `cd app/macos && ./build.sh` installs `~/Applications/Factory.app`; `swift test` runs its tests. Jobs reach `merged` or `rejected` only through `merge`, `human-merge` and `reject`, never `step`.

Each job works in its own git worktree, a full checkout of the repo at `.worktrees/<job-id>` (gitignored). A tool run from the repo root that doesn't read `.gitignore` sees those copies too; exclude `.worktrees/` in its config.
