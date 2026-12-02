# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Surface (repo `Rychach/Surface.ai`, crate `cloud_surf`) is a motorcycle-rider assistant. Its voice agent is **Marie** (wake phrase "Hey Marie"). One Rust server holds all of Marie's tools, accounts, memory and knowledge; the clients (iOS, Android, web, Mac) are thin and hold no secrets.

## Commands

```sh
cargo build
cargo test                              # whole suite (~180 tests, all in-file `mod tests`)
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
- **Model proxy** (`marie_llm.rs`): the Vapi assistant uses provider `custom-llm` pointed at `POST /vapi/llm`. The server receives OpenAI-style chat-completions requests, calls the Claude Messages API with streaming and prompt caching, runs tools in-process (no round trip through Vapi), and streams SSE back. `vapi-sync` switches to the proxy when `GET /vapi/llm/ready` is true; `MARIE_PROXY=off` makes Vapi call Claude directly and use `POST /vapi/tools` instead. Vapi routinely cancels and re-sends requests while the rider is still talking: that is `RoundError::Cancelled`, not a failure, and tool results are reused for a short window so actions don't run twice. Each turn logs a `marie_turn` line with timings; use those when debugging latency.
- **Knowledge** (`knowledge.rs` + `rider_law.rs`, `rider_aids.rs`, `riding_coach.rs`, `owner_manual.rs`): Marie answers law, rider-aid, coaching and manual questions only from bundled, sourced entries in `src/knowledge/*.json` and from manuals in `data/manuals/`. Each module has tests that real rider phrasings find the right entry; add one when adding entries.
- **Accounts** (`auth.rs`): Argon2 passwords, TOTP two-factor, recovery codes, lockout, password reset that requires a second factor. State is JSON files next to `HUD_ACCOUNTS_PATH`. `memory.rs` is per-rider memory, written from Vapi's end-of-call structured output (`POST /vapi/events`).
- **Garage** (`garage.rs` + `src/web/garage.html`, served at `/marie/garage`): three tabs. *Maintenance* is a 3D motorcycle (three.js, vendored; an original generic model built from primitives in the page) whose parts carry the active bike's maintenance and repair log. *Paddock* is the rider's motorcycles, each with its own log; one is active and is the bike Marie answers for (`GarageStore::active_bike`). *Gear* is riding gear filtered by category. Part ids and gear categories are shared between `garage.rs` (`PARTS`, `GEAR_CATEGORIES`) and the page; the "due" rule is implemented in both (`BikeLog::due` and `dueIds`) and must stay the same. The page saves the whole paddock through `POST /api/garage/save`; Marie reads a summary through `get_garage`. No service intervals are built in: due dates are whatever the rider entered.
- **Bike catalog** (`bike_catalog.rs`): the cascading Year, Make, Model dropdowns (`GET /api/bikes/years|makes|models`). Data comes live from the US NHTSA vPIC database and is cached in memory; only the brand list is curated. Makes sent upstream always come from that list, never from request text.
- **Road conditions** (`road_conditions.rs`): official conditions near a position from public feeds, no keys: Caltrans district feeds (lane closures, chain controls, sign messages), the CHP statewide incident feed, and National Weather Service alerts. Fetched server-side, cached for a few minutes, reduced to one `Condition` list. CHP dispatcher notes are dropped on purpose (they describe people and vehicles). Rider hazard reports (`route_safety::HazardMap`, in memory, 30 minutes) are merged in by the route. Served by `POST /api/road/conditions`; Marie reads the same data through `get_road_conditions`.
- **Rides** (`rides.rs`, `POST /api/rides*`): ride summaries per account. The GPS track never leaves the device; keep it that way.
- **Community board** (`meetups.rs`, `POST /api/community/meetups*`): rides and meetups riders post for others nearby. Responses carry the host's first name and a count of who is going, never emails. (`community.rs` is an older stub for social-network providers and returns nothing.)
- **Web pages**: `/marie/` (Marie), `/marie/ride`, `/marie/garage`, `/marie/community`. `src/web/app.js` is shared: importing it adds the bottom navigation, and it holds the API helper, units, geolocation and the Leaflet loader. `app.css` styles the Ride and Community pages. Maps use vendored Leaflet with OpenStreetMap tiles (keep the attribution).
- `build.rs` stamps the build time so `/version` shows how old a running binary is.

### Clients

- `src/web/marie.html`: the Marie web app (PWA), compiled into the binary by `web_app.rs` and served at `/marie/`. Uses the vendored Vapi web SDK.
- `desktop/macos`: SwiftPM app that wraps `/marie/` in a WKWebView with a menu-bar item and a global shortcut. Vapi's Swift SDK is iOS-only, so the Mac uses the web SDK.
- `mobile/ios` (Swift, Vapi Swift SDK) and `mobile/android` (Kotlin).

### Configuration

- Local secrets live in the git-ignored `.env.vapi`; production secrets are Fly secrets (`VAPI_PRIVATE_KEY`, `VAPI_PUBLIC_KEY`, `VAPI_SERVER_SECRET`, `ANTHROPIC_API_KEY`). Non-secret settings are in `fly.toml` and the `Dockerfile` (`HUD_*` paths, `HUD_MFA_REQUIRED`).
- Server-to-server requests from Vapi are authenticated with `VAPI_SERVER_SECRET` (header `X-Vapi-Secret`, or a bearer token on `/vapi/llm`).
- Tuning knobs: `MARIE_MODEL`, `MARIE_EFFORT`, `MARIE_THINKING`, `MARIE_PROXY`.

## Project rules

- **Marie answers first.** She answers any question directly, in the order asked, with no unrequested riding or safety talk. Keep prompt changes consistent with this.
- **Marie doesn't invent facts** about law or bike specifications; those come only from the bundled knowledge with a source.
- **Owner's manual text is copyrighted.** It stays in `data/manuals/` on the server (git-ignored) and is never committed or shipped in an app.
- **No private keys in any client.** Clients get only the Vapi public key.
- **The repository is public.** Don't put the owner's home town, ZIP code or other personal details in code, fixtures or docs; use neutral Bay Area places in examples.
- **Measure before claiming a speed-up.** Compare `marie_turn` timings or Vapi call metrics before and after.
- CodeRabbit reviews pull requests into `main` using `.coderabbit.yaml`, which carries per-path review notes worth reading before changing those files.
