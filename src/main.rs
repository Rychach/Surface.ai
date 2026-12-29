mod actions;
mod alert_audio;
mod auth;
mod bike_catalog;
mod build_info;
mod community;
mod coyote;
mod dev_keys;
mod garage;
mod http_guard;
mod hud;
mod hud_transport;
mod knowledge;
mod live;
mod marie_llm;
mod mcp;
mod meetups;
mod music;
mod memory;
mod nav;
mod navigation;
mod places;
mod owner_manual;
mod routing;
mod proximity;
mod rider_aids;
mod rider_law;
mod rides;
mod road_conditions;
mod riding_coach;
mod route_safety;
mod safety;
mod secure_store;
mod sensors;
mod surface;
mod telemetry;
mod timing;
mod traffic;
mod ui;
mod vapi;
mod voice_tools;
mod web_app;
mod wake;
mod web_tools;

use base64::Engine;
use navigation::{route_url, NavigationApp};
use reqwest::Client;
use serde::Deserialize;
use std::{env, error::Error, fmt};
use tokio::io::AsyncWriteExt;
use tracing::Instrument;

/// What a visitor gets at the bare address ("/"): a page that moves them to the app at once.
/// It has no script; the link is there for a browser that ignores the refresh.
const ROOT_HTML: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta http-equiv="refresh" content="0; url=/marie/"><title>Surface</title></head><body><p><a href="/marie/">Open Surface</a></p></body></html>"#;
const GEOCODING_ENDPOINT: &str = "https://maps.googleapis.com/maps/api/geocode/json";
const MAPS_NAVIGATION_ENDPOINT: &str = "https://www.google.com/maps/dir/?api=1";

#[derive(Debug)]
pub enum NavigationError {
    MissingApiKey,
    Google(String),
    MissingLocation,
    Http(reqwest::Error),
    Json(serde_json::Error),
}

impl fmt::Display for NavigationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingApiKey => write!(f, "GOOGLE_MAPS_API_KEY is not set"),
            Self::Google(status) => write!(f, "Google Maps API error: {status}"),
            Self::MissingLocation => write!(f, "Google Maps returned no matching location"),
            Self::Http(error) => write!(f, "HTTP error: {error}"),
            Self::Json(error) => write!(f, "JSON error: {error}"),
        }
    }
}

impl Error for NavigationError {}

impl From<reqwest::Error> for NavigationError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error)
    }
}

impl From<serde_json::Error> for NavigationError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// A short one-way label for a rider in logs, so log lines about the same
/// rider can be matched up without the log holding their email address.
pub(crate) fn log_id(email: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(&Sha256::digest(email.to_lowercase().as_bytes())[..5])
}

fn now_unix() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Decide what, if anything, should be spoken to the rider right now.
/// A fast-closing vehicle always outranks a road-surface hazard, and only
/// the single closest hazard is spoken to avoid a stream of alerts.
fn spoken_alert_text(frame: &hud::HudFrame) -> Option<String> {
    if let Some(alert) = &frame.proximity_alert {
        return Some(alert.message.clone());
    }
    frame
        .nearby_hazards
        .first()
        .filter(|hazard| hazard.distance_m <= 60.0)
        .map(|hazard| hazard.message.clone())
}

#[derive(Debug, Deserialize)]
struct GeocodeResponse {
    status: String,
    error_message: Option<String>,
    results: Vec<GeocodeResult>,
}

#[derive(Debug, Deserialize)]
struct GeocodeResult {
    formatted_address: String,
    geometry: Geometry,
}

#[derive(Debug, Deserialize)]
struct Geometry {
    location: Coordinates,
}

#[derive(Debug, Deserialize)]
struct Coordinates {
    lat: f64,
    lng: f64,
}

/// Resolve a destination with Google Maps and return a browser navigation URL.
///
/// Set `GOOGLE_MAPS_API_KEY` before calling this function. The key needs access
/// to the Google Maps Geocoding API and should never be committed to source.
pub async fn navigate_to(destination: &str) -> Result<String, NavigationError> {
    let destination = destination.trim();
    if destination.is_empty() {
        return Err(NavigationError::MissingLocation);
    }

    let api_key = env::var("GOOGLE_MAPS_API_KEY").map_err(|_| NavigationError::MissingApiKey)?;

    let response = Client::new()
        .get(GEOCODING_ENDPOINT)
        .query(&[("address", destination), ("key", api_key.as_str())])
        .send()
        .await?
        .error_for_status()?
        .json::<GeocodeResponse>()
        .await?;

    if response.status != "OK" {
        return Err(NavigationError::Google(
            response.error_message.unwrap_or(response.status),
        ));
    }

    let location = response
        .results
        .first()
        .ok_or(NavigationError::MissingLocation)?;

    let url = format!(
        "{MAPS_NAVIGATION_ENDPOINT}&destination={}&destination_place_id=&travelmode=driving",
        urlencoding::encode(&format!(
            "{},{}",
            location.geometry.location.lat, location.geometry.location.lng
        ))
    );

    println!("Destination: {}", location.formatted_address);
    Ok(url)
}

#[tokio::main]
async fn main() {
    let mut args = env::args().skip(1);
    let command = args.next();

    match command.as_deref() {
        None | Some("live") => {
            if let Err(error) =
                live::run_live_session(tokio::io::stdin(), tokio::io::stdout()).await
            {
                eprintln!("Live session failed: {error}");
                std::process::exit(1);
            }
        }
        Some("alert-audio") => {
            let message = args.collect::<Vec<_>>().join(" ");
            match alert_audio::generate_spoken_alert(&message).await {
                Ok(audio) => tokio::io::stdout().write_all(&audio).await.unwrap(),
                Err(error) => {
                    eprintln!("Alert audio failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        Some("community") => {
            if let Err(error) = community_mode().await {
                eprintln!("Community search failed: {error}");
                std::process::exit(1);
            }
        }
        Some("hud") => {
            if let Err(error) = hud_mode().await {
                eprintln!("HUD input failed: {error}");
                std::process::exit(1);
            }
        }
        Some("hud-server") => {
            let port = args.next().unwrap_or_else(|| "8787".to_owned());
            let bind_host_preview = env::var("HUD_BIND_HOST").unwrap_or_else(|_| "127.0.0.1".to_owned());
            let _telemetry_guard = telemetry::init(&bind_host_preview, &port);
            if let Err(error) = hud_server(&port).await {
                eprintln!("HUD server failed: {error}");
                std::process::exit(1);
            }
        }
        // Prints the Vapi assistant definition for this server's public URL.
        Some("vapi-assistant") => {
            let Some(public_url) = args.next() else {
                eprintln!("Usage: cloud_surf vapi-assistant <public-https-url>");
                std::process::exit(2);
            };
            let credential_id = env::var("VAPI_CREDENTIAL_ID").ok().filter(|value| !value.is_empty());
            let model = env::var("VAPI_MODEL").unwrap_or_else(|_| vapi::DEFAULT_MODEL.to_owned());
            let learnings_id = env::var("VAPI_LEARNINGS_OUTPUT_ID").ok().filter(|value| !value.is_empty());
            let definition = vapi::assistant_definition(&public_url, credential_id.as_deref(), &model, learnings_id.as_deref());
            println!("{}", serde_json::to_string_pretty(&definition).unwrap_or_default());
        }
        // Creates the Vapi assistant, or updates VAPI_ASSISTANT_ID, using VAPI_PRIVATE_KEY.
        Some("reset-code") => {
            // Support: a one-time code for a rider who lost their password and authenticator.
            let Some(email) = args.next() else {
                eprintln!("Usage: cloud_surf reset-code <email>");
                std::process::exit(2);
            };
            let path = env::var("HUD_ACCOUNTS_PATH").unwrap_or_else(|_| "data/accounts.json".to_owned());
            match auth::issue_support_reset_code(std::path::Path::new(&path), &email) {
                Ok(code) => {
                    println!("Support reset code for {email}: {code}");
                    println!("Works once, for 30 minutes, in Forgot password? on the sign-in screen.");
                    println!("After the reset the rider sets up their authenticator again.");
                }
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
        Some("vapi-sync") => {
            let Some(public_url) = args.next() else {
                eprintln!("Usage: VAPI_PRIVATE_KEY=... cloud_surf vapi-sync <public-https-url>");
                std::process::exit(2);
            };
            match vapi::sync_assistant(&public_url).await {
                Ok(outcome) => {
                    println!("Vapi assistant ready: {}", outcome.assistant_id);
                    println!(
                        "Marie's model: {}",
                        if outcome.proxy { "this server's proxy (Claude API)" } else { "Vapi calls Claude directly" }
                    );
                    if let Some(id) = outcome.new_llm_credential_id {
                        println!("Created the model-proxy credential. Add VAPI_LLM_CREDENTIAL_ID={id} to .env.vapi so it is reused.");
                    }
                    if let Some(id) = outcome.new_learnings_output_id {
                        println!("Created the learning extraction. Add VAPI_LEARNINGS_OUTPUT_ID={id} to .env.vapi so it is reused.");
                    }
                }
                Err(error) => {
                    eprintln!("Vapi sync failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        Some("--help") | Some("-h") => {
            println!("Usage: cloud_surf [live]");
            println!("       cloud_surf hud-server [port]");
            eprintln!("       cloud_surf hud-server [port]");
            println!("       cloud_surf hud < telemetry.jsonl");
            eprintln!("       cloud_surf hud < telemetry.jsonl");
            eprintln!(
                "       cloud_surf navigate <waze|google-maps|apple-maps|coyote> <destination>"
            );
            println!();
            println!("Default mode connects to Gemini 3.1 Flash Live.");
            println!("Pipe 16 kHz PCM microphone input to stdin and receive PCM audio on stdout.");
        }
        Some("navigate") => {
            let app = args.next().unwrap_or_else(|| "google-maps".to_owned());
            let destination = args.collect::<Vec<_>>().join(" ");
            if destination.trim().is_empty() {
                eprintln!(
                    "Usage: cloud_surf navigate <waze|google-maps|apple-maps|coyote> <destination>"
                );
                std::process::exit(2);
            }
            let app = match app.parse::<NavigationApp>() {
                Ok(app) => app,
                Err(error) => {
                    eprintln!("Navigation failed: {error}");
                    std::process::exit(2);
                }
            };
            println!("Open in {app}: {}", route_url(app, &destination));
        }
        Some(other) => {
            eprintln!("Unknown command: {other}");
            eprintln!(
                "       cloud_surf navigate <waze|google-maps|apple-maps|coyote> <destination>"
            );
            std::process::exit(2);
        }
    }
}

async fn community_mode() -> Result<(), Box<dyn Error>> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let search: community::RideSearch = serde_json::from_str(&line)?;
        println!("{}", serde_json::to_string(&community::search(search))?);
    }
    Ok(())
}

async fn hud_mode() -> Result<(), Box<dyn Error>> {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let input: hud::HudInput = serde_json::from_str(&line)?;
        let frame = hud::render(input);
        println!("{}", hud_transport::encode_json(&frame)?);
    }
    Ok(())
}

/// Accept rider voice connections on a dedicated port and bridge each one
/// to Gemini Live. Kept separate from the main HTTP listener because the
/// HUD server's request parsing is hand-rolled and does not implement a
/// WebSocket upgrade; this listener performs the WebSocket handshake
/// directly on each freshly accepted connection instead.
async fn run_voice_bridge(
    bind_host: &str,
    port: u16,
    state: voice_tools::VoiceAgentState,
    accounts: std::sync::Arc<auth::AccountStore>,
) -> Result<(), Box<dyn Error>> {
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::protocol::{frame::coding::CloseCode, CloseFrame};

    let listener = TcpListener::bind((bind_host, port)).await?;
    eprintln!("Rider voice bridge listening on ws://{bind_host}:{port}");
    loop {
        let (socket, _) = listener.accept().await?;
        let state = state.clone();
        let accounts = std::sync::Arc::clone(&accounts);
        tokio::spawn(async move {
            // The session token arrives on the WebSocket handshake, either as
            // `Authorization: Bearer <token>` or a `?token=` query parameter.
            let mut token: Option<String> = None;
            let mut hands_free = false;
            let handshake = tokio_tungstenite::accept_hdr_async(socket, |request: &Request, response: Response| {
                token = request
                    .headers()
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.strip_prefix("Bearer "))
                    .map(str::to_owned)
                    .or_else(|| {
                        request.uri().query().and_then(|query| {
                            query.split('&').find_map(|pair| pair.strip_prefix("token=").map(str::to_owned))
                        })
                    });
                hands_free = request.uri().query().is_some_and(|query| {
                    query.split('&').any(|pair| matches!(pair, "hands_free=1" | "hands_free=true"))
                });
                Ok(response)
            })
            .await;
            let mut ws_stream = match handshake {
                Ok(ws_stream) => ws_stream,
                Err(error) => {
                    eprintln!("Voice WebSocket handshake failed: {error}");
                    return;
                }
            };

            // Voice sessions spend Gemini quota and expose profile data, so
            // they require a signed-in rider.
            let account = match token {
                Some(token) => accounts.authenticate(&token).await,
                None => None,
            };
            let Some(account) = account else {
                let _ = ws_stream
                    .close(Some(CloseFrame { code: CloseCode::Policy, reason: "Sign in to use the voice assistant.".into() }))
                    .await;
                return;
            };

            let (mut session, outbound_rx) = voice_tools::SessionContext::new(Some(account));
            session.hands_free = hands_free;
            if let Err(error) = live::bridge_phone_voice(ws_stream, state, session, outbound_rx).await {
                eprintln!("Voice session failed: {error}");
            }
        });
    }
}

async fn hud_server(port: &str) -> Result<(), Box<dyn Error>> {
    use std::sync::Arc;
    use tokio::io::{AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tokio::sync::RwLock;

    eprintln!("{}", build_info::startup_banner());

    let bind_host = env::var("HUD_BIND_HOST").unwrap_or_else(|_| "127.0.0.1".to_owned());
    let listener = TcpListener::bind((bind_host.as_str(), port.parse::<u16>()?)).await?;
    // Rider data is encrypted on disk when SURFACE_DATA_KEY is set; production
    // (HUD_REQUIRE_DATA_KEY=true) refuses to run without it.
    match secure_store::check() {
        Ok(true) => eprintln!("Rider data is encrypted at rest."),
        Ok(false) => eprintln!("WARNING: SURFACE_DATA_KEY is not set; rider data is stored unencrypted (owner-only files)."),
        Err(error) => {
            eprintln!("Refusing to start: {error}.");
            std::process::exit(78);
        }
    }
    // Each rider's latest ride frame, keyed by account email.
    let latest: voice_tools::Frames = Arc::new(RwLock::new(std::collections::HashMap::new()));
    let rate_limiter = Arc::new(http_guard::RateLimiter::new());
    let connection_slots = Arc::new(tokio::sync::Semaphore::new(http_guard::MAX_CONNECTIONS));
    let body_budget = Arc::new(http_guard::BodyBudget::default());
    let hazards = Arc::new(RwLock::new(route_safety::HazardMap::new()));
    // What each rider's own hazard sensors report right now (in memory only).
    let sensor_hub = Arc::new(RwLock::new(sensors::SensorHub::new()));
    let last_spoken = Arc::new(RwLock::new(std::collections::HashMap::<String, Option<String>>::new()));
    let accounts = Arc::new(
        auth::AccountStore::load(
            env::var("HUD_ACCOUNTS_PATH")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::path::PathBuf::from("data/accounts.json")),
        )
        .await,
    );

    // What Marie remembers about each rider, kept next to the accounts file.
    let rider_memory = Arc::new(
        memory::RiderMemory::load(
            env::var("HUD_MEMORY_PATH")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::path::PathBuf::from("data/rider_memory.json")),
        )
        .await,
    );
    // Maintenance and repair logs from the Garage page.
    let garage_store = Arc::new(
        garage::GarageStore::load(
            env::var("HUD_GARAGE_PATH")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::path::PathBuf::from("data/garage.json")),
        )
        .await,
    );
    // Ride summaries and the community board.
    let ride_store = Arc::new(
        rides::RideStore::load(env::var("HUD_RIDES_PATH").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from("data/rides.json"))).await,
    );
    let meetup_board = Arc::new(
        meetups::MeetupBoard::load(env::var("HUD_COMMUNITY_PATH").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from("data/community.json"))).await,
    );
    // Song identification: Spotify links and the recognition service.
    let music_service = Arc::new(
        music::MusicService::load(env::var("HUD_MUSIC_PATH").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from("data/music.json"))).await,
    );
    // Developer keys for the MCP endpoint, kept beside the accounts file.
    let dev_keys = Arc::new(
        dev_keys::DevKeyStore::load(dev_keys::path_beside(
            &env::var("HUD_ACCOUNTS_PATH").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from("data/accounts.json")),
        ))
        .await,
    );
    // Owner's manuals the rider supplied (git-ignored data, never in the code).
    let manuals_dir = env::var("HUD_MANUALS_DIR").unwrap_or_else(|_| "data/manuals".to_owned());
    let owner_manuals = Arc::new(owner_manual::OwnerManuals::load_dir(std::path::Path::new(&manuals_dir)));
    eprintln!("Owner's manuals loaded: {} {:?}", owner_manuals.len(), owner_manuals.titles());
    let voice_agent_state = voice_tools::VoiceAgentState::new(Arc::clone(&latest), Arc::clone(&hazards))
        .with_memory(Arc::clone(&rider_memory))
        .with_garage(Arc::clone(&garage_store))
        .with_music(Arc::clone(&music_service))
        .with_sensors(Arc::clone(&sensor_hub))
        .with_manuals(owner_manuals);
    let voice_port = env::var("HUD_VOICE_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or_else(|| port.parse::<u16>().unwrap_or(8787) + 1);
    let voice_bind_host = bind_host.clone();
    let voice_accounts = Arc::clone(&accounts);
    // Vapi calls run their tools through the same agent state as Gemini sessions.
    let vapi_agent_state = voice_agent_state.clone();
    let vapi_sessions = Arc::new(vapi::VapiSessions::new());
    // What a developer key can reach: the same stores Marie uses, and no others.
    // The Hosts the MCP endpoint answers to. Unset (a developer's own machine)
    // means this machine only, on the server's port; a deployed server reached
    // by its public name then answers MCP with 403 until the name is listed.
    // A value that is set but wrong stops the server.
    let allowed_mcp_hosts = match env::var("MCP_ALLOWED_HOSTS") {
        Ok(raw) => mcp::parse_allowed_hosts(&raw),
        Err(_) => {
            eprintln!("MCP_ALLOWED_HOSTS is not set: the MCP endpoint answers only to localhost:{port} and 127.0.0.1:{port}.");
            mcp::parse_allowed_hosts(&format!("localhost:{port},127.0.0.1:{port}"))
        }
    }
    .map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidInput, message))?;
    let mcp_stores = mcp::Stores {
        keys: Arc::clone(&dev_keys),
        memory: vapi_agent_state.memory.clone(),
        garage: vapi_agent_state.garage.clone(),
        rides: Arc::clone(&ride_store),
        actions: Arc::clone(&vapi_agent_state.actions),
        allowed_hosts: Arc::new(allowed_mcp_hosts),
    };
    tokio::spawn(async move {
        if let Err(error) = run_voice_bridge(&voice_bind_host, voice_port, voice_agent_state, voice_accounts).await {
            eprintln!("Voice bridge failed: {error}");
        }
    });

    // Files written before encryption was turned on are encrypted now, not
    // whenever they next happen to change. (They have all just been loaded
    // successfully, so their contents are known to be good.)
    {
        let path_of = |variable: &str, default: &str| env::var(variable).map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from(default));
        let accounts_path = path_of("HUD_ACCOUNTS_PATH", "data/accounts.json");
        let files = [
            accounts_path.with_extension("sessions.json"),
            accounts_path.with_extension("reset-codes.json"),
            dev_keys::path_beside(&accounts_path),
            accounts_path,
            path_of("HUD_MEMORY_PATH", "data/rider_memory.json"),
            path_of("HUD_GARAGE_PATH", "data/garage.json"),
            path_of("HUD_RIDES_PATH", "data/rides.json"),
            path_of("HUD_COMMUNITY_PATH", "data/community.json"),
            path_of("HUD_MUSIC_PATH", "data/music.json"),
        ];
        for file in files {
            match secure_store::encrypt_existing(&file) {
                Ok(true) => eprintln!("Encrypted {}.", file.file_name().and_then(|name| name.to_str()).unwrap_or("a data file")),
                Ok(false) => {}
                // A file left in plain form must not go unnoticed. Where
                // encryption is required, the server does not run beside it.
                Err(error) => {
                    eprintln!("Could not encrypt {}: {error}", file.display());
                    if env::var("HUD_REQUIRE_DATA_KEY").is_ok_and(|value| matches!(value.trim().to_lowercase().as_str(), "1" | "true" | "yes" | "on")) {
                        eprintln!("Refusing to start with an unencrypted data file. Nothing was changed.");
                        std::process::exit(78);
                    }
                }
            }
        }
    }

    eprintln!(
        "Marie knows {} verified California law entries, {} rider-aid entries and {} riding-coach entries",
        rider_law::entry_count(),
        rider_aids::entry_count(),
        riding_coach::entry_count()
    );
    eprintln!("HUD dashboard listening on http://{bind_host}:{port}");
    loop {
        // Wait for a free slot before accepting, so a flood of connections
        // queues in the kernel instead of piling up tasks and memory here.
        let slot = Arc::clone(&connection_slots).acquire_owned().await?;
        let (mut socket, _) = listener.accept().await?;
        let rate_limiter = Arc::clone(&rate_limiter);
        let body_budget = Arc::clone(&body_budget);
        let latest = Arc::clone(&latest);
        let hazards = Arc::clone(&hazards);
        let sensor_hub = Arc::clone(&sensor_hub);
        let last_spoken = Arc::clone(&last_spoken);
        let accounts = Arc::clone(&accounts);
        let ride_store = Arc::clone(&ride_store);
        let meetup_board = Arc::clone(&meetup_board);
        let vapi_agent_state = vapi_agent_state.clone();
        let vapi_sessions = Arc::clone(&vapi_sessions);
        let dev_keys = Arc::clone(&dev_keys);
        let mcp_stores = mcp_stores.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let peer_addr = socket.peer_addr().ok();
            // True when the request comes from the machine running the server,
            // so the voice test page can send it to `localhost` (secure context).
            let same_machine = match (peer_addr, socket.local_addr().ok()) {
                (Some(peer), Some(local)) => peer.ip() == local.ip() || peer.ip().is_loopback(),
                _ => false,
            };
            let result: Result<(), Box<dyn Error + Send + Sync>> = async {
                // Size limits and a time limit apply to every request. The head is
                // read first, so a caller can be refused before its body is held.
                let mut reader = BufReader::new(&mut socket);
                let refuse = |status: &str, message: &str, extra: &str| {
                    let reply = serde_json::json!({"error": message}).to_string();
                    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{extra}{}Connection: close\r\n\r\n{reply}", reply.len(), http_guard::SECURITY_HEADERS)
                };
                let head = match http_guard::read_head(&mut reader).await {
                    Ok(head) => head,
                    Err(reject) => {
                        if let Some((status, message)) = reject.response() {
                            let _ = reader.get_mut().write_all(refuse(status, message, "").as_bytes()).await;
                        }
                        return Ok(());
                    }
                };
                // Per-address limits. Behind Fly the real caller is in Fly-Client-IP.
                if let Some(ip) = http_guard::client_ip(&head.headers, peer_addr.map(|peer| peer.ip())) {
                    if !rate_limiter.allow(ip, http_guard::classify(&head.request_line)) {
                        reader.get_mut().write_all(refuse("429 Too Many Requests", "Too many requests. Wait a moment and try again.", "Retry-After: 30\r\n").as_bytes()).await?;
                        return Ok(());
                    }
                }
                // Vapi's routes are the only ones that accept large bodies, and
                // they carry a shared secret: check it now, so a stranger can't
                // make the server hold megabytes it will only throw away.
                if head.request_line.starts_with("POST /vapi/") {
                    let authorization = http_guard::header(&head.headers, "Authorization");
                    let secret = http_guard::header(&head.headers, "X-Vapi-Secret");
                    let known = if head.request_line.starts_with("POST /vapi/llm") {
                        marie_llm::authorized(authorization.as_deref(), secret.as_deref())
                    } else {
                        vapi::secret_matches(&secret.unwrap_or_default(), &env::var("VAPI_SERVER_SECRET").unwrap_or_default())
                    };
                    if !known {
                        reader.get_mut().write_all(refuse("401 Unauthorized", "invalid secret", "").as_bytes()).await?;
                        return Ok(());
                    }
                }
                let body = match http_guard::read_body(&mut reader, &head, &body_budget).await {
                    Ok(body) => body,
                    Err(reject) => {
                        if let Some((status, message)) = reject.response() {
                            let _ = reader.get_mut().write_all(refuse(status, message, "").as_bytes()).await;
                        }
                        return Ok(());
                    }
                };
                drop(reader);
                // `body` keeps its share of the body budget until the request ends.
                let http_guard::Head { request_line, headers, .. } = head;
                let body_guard = body;
                let body = &body_guard.bytes;
                let header = |name: &str| http_guard::header(&headers, name);
                // The Marie web app (HTML, script, icons) is served as raw bytes.
                if let Some(asset) = web_app::asset(&request_line) {
                    let response_head = format!(
                        "HTTP/1.1 200 OK\r\n\
                         Content-Type: {}\r\n\
                         Content-Length: {}\r\n\
                         Cache-Control: {}\r\n\
                         {}{}Connection: close\r\n\r\n",
                        asset.content_type,
                        asset.body.len(),
                        asset.cache_control,
                        asset.content_security_policy,
                        if asset.frameable {
                            http_guard::FRAMEABLE_SECURITY_HEADERS.as_str()
                        } else {
                            http_guard::SECURITY_HEADERS
                        }
                    );

                    socket.write_all(response_head.as_bytes()).await?;
                    socket.write_all(asset.body).await?;
                    return Ok(());
                }

                // The MCP endpoint accepts only its exact paths. Host/origin validation
                // and developer-key authentication are performed by mcp::handle.
                if matches!(
                    request_line.split_whitespace().nth(1),
                    Some("/mcp" | "/mcp/")
                ) {
                    let http_method = request_line.split_whitespace().next().unwrap_or("");
                    let mut reply = mcp::handle(&mcp_stores, http_method, &headers, body).await;

                    // Rate-limit requests that did not authenticate with a live developer key.
                    if reply.unauthenticated {
                        if let Some(ip) =
                            http_guard::client_ip(&headers, peer_addr.map(|peer| peer.ip()))
                        {
                            if !rate_limiter.allow(ip, http_guard::Class::Auth) {
                                reply.status = "429 Too Many Requests";
                                reply.headers = "Retry-After: 30\r\n".to_owned();
                                reply.body = r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Too many attempts. Wait a moment and try again."}}"#.to_owned();
                            }
                        }
                    }

                    let content_type = if reply.body.is_empty() {
                        ""
                    } else {
                        "Content-Type: application/json\r\n"
                    };

                    let response_head = format!(
                        "HTTP/1.1 {}\r\n\
                         {content_type}\
                         Content-Length: {}\r\n\
                         Cache-Control: no-store\r\n\
                         {}{}Connection: close\r\n\r\n",
                        reply.status,
                        reply.body.len(),
                        reply.headers,
                        http_guard::SECURITY_HEADERS,
                    );

                    socket.write_all(response_head.as_bytes()).await?;
                    if !reply.body.is_empty() {
                        socket.write_all(reply.body.as_bytes()).await?;
                    }
                    return Ok(());
                }

                let bearer = header("Authorization")
                    .and_then(|value| value.strip_prefix("Bearer ").map(str::to_owned));
                // The signed-in rider, looked up once for the routes that need one.
                let rider = match bearer.as_deref() {
                    Some(token) => accounts.authenticate(token).await,
                    None => None,
                };
                let sign_in_first = || ("401 Unauthorized", "application/json", r#"{"error":"Sign in first."}"#.to_owned());
                // Marie's model proxy: Vapi's custom-LLM calls, streamed back.
                if request_line.starts_with("POST /vapi/llm") || request_line.starts_with("GET /vapi/llm/ready") {
                    if !marie_llm::authorized(header("Authorization").as_deref(), header("X-Vapi-Secret").as_deref()) {
                        let reply = r#"{"error":"invalid secret"}"#;
                        let head = format!("HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n", reply.len(), http_guard::SECURITY_HEADERS);
                        socket.write_all(head.as_bytes()).await?;
                        socket.write_all(reply.as_bytes()).await?;
                        return Ok(());
                    }
                    if request_line.starts_with("GET ") {
                        let reply = serde_json::json!({"ready": marie_llm::ready()}).to_string();
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n", reply.len(), http_guard::SECURITY_HEADERS);
                        socket.write_all(head.as_bytes()).await?;
                        socket.write_all(reply.as_bytes()).await?;
                        return Ok(());
                    }
                    let payload = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                    // `X-Marie-Thinking` (behind the same secret) lets timing tests compare thinking modes.
                    let thinking = header("X-Marie-Thinking");
                    marie_llm::respond(&mut socket, &vapi_sessions, &vapi_agent_state, &payload, thinking.as_deref()).await?;
                    return Ok(());
                }
                let (status, content_type, response_body) = if request_line.starts_with("POST /vapi/tools")
                    || request_line.starts_with("POST /vapi/events")
                {
                    let expected = env::var("VAPI_SERVER_SECRET").unwrap_or_default();
                    if expected.is_empty() {
                        ("503 Service Unavailable", "application/json", r#"{"error":"VAPI_SERVER_SECRET is not configured"}"#.to_owned())
                    } else if !vapi::secret_matches(&header("X-Vapi-Secret").unwrap_or_default(), &expected) {
                        ("401 Unauthorized", "application/json", r#"{"error":"invalid secret"}"#.to_owned())
                    } else {
                        match serde_json::from_slice::<serde_json::Value>(&body) {
                            Ok(payload) if request_line.starts_with("POST /vapi/events") => {
                                // End-of-call reports: what Marie learned from the conversation.
                                let reply = vapi_sessions.handle_server_event(vapi_agent_state.memory.as_deref(), &payload).await;
                                ("200 OK", "application/json", reply.to_string())
                            }
                            Ok(payload) => {
                                // Vapi expects HTTP 200 with per-call results, even for tool errors.
                                let reply = vapi_sessions.handle_tool_calls(&vapi_agent_state, &payload).await;
                                ("200 OK", "application/json", reply.to_string())
                            }
                            Err(_) => ("400 Bad Request", "application/json", r#"{"error":"invalid JSON"}"#.to_owned()),
                        }
                    }
                } else if request_line.starts_with("POST /api/csp-report") {
                    // A browser telling us a page's security policy blocked (or,
                    // in report-only mode, would have blocked) something.
                    if let Some((directive, blocked)) = http_guard::policy_violation(body) {
                        tracing::info!(directive = %directive, blocked = %blocked, "csp_violation");
                    }
                    ("204 No Content", "application/json", String::new())
                } else if request_line.starts_with("POST /api/account/") {
                    // Rider controls: download everything Surface holds about
                    // them, or sign out on every device.
                    let payload = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                    let path = request_line.split_whitespace().nth(1).unwrap_or("");
                    match (&rider, path) {
                        (None, _) => sign_in_first(),
                        (Some(account), "/api/account/developer-keys") => {
                            match payload.get("action").and_then(|value| value.as_str()).unwrap_or("") {
                                "list" => ("200 OK", "application/json", serde_json::json!({"keys": dev_keys.list(&account.email).await}).to_string()),
                                "create" => {
                                    let code = payload.get("code").and_then(|value| value.as_str()).unwrap_or("");
                                    match accounts.confirm_code(&account.email, code).await {
                                        Err(error) => {
                                            let (status, message) = error.status_and_message();
                                            (status, "application/json", serde_json::json!({"error": message}).to_string())
                                        }
                                        Ok(()) => {
                                            let label = payload.get("label").and_then(|value| value.as_str()).unwrap_or("Developer key");
                                            match dev_keys.create(&account.email, label).await {
                                                Ok((key, public)) => ("201 Created", "application/json", serde_json::json!({"key": key, "details": public, "warning": "Copy this key now; it will not be shown again."}).to_string()),
                                                Err(error) => {
                                                    let (status, message) = error.status_and_message();
                                                    (status, "application/json", serde_json::json!({"error": message}).to_string())
                                                }
                                            }
                                        }
                                    }
                                }
                                "revoke" => {
                                    let code = payload.get("code").and_then(|value| value.as_str()).unwrap_or("");
                                    match accounts.confirm_code(&account.email, code).await {
                                        Err(error) => {
                                            let (status, message) = error.status_and_message();
                                            (status, "application/json", serde_json::json!({"error": message}).to_string())
                                        }
                                        Ok(()) => {
                                            let id = payload.get("id").and_then(|value| value.as_str()).unwrap_or("");
                                            match dev_keys.revoke(&account.email, id).await {
                                                Ok(true) => ("200 OK", "application/json", r#"{"revoked":true}"#.to_owned()),
                                                Ok(false) => ("404 Not Found", "application/json", r#"{"error":"Key not found."}"#.to_owned()),
                                                Err(error) => {
                                                    let (status, message) = error.status_and_message();
                                                    (status, "application/json", serde_json::json!({"error": message}).to_string())
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => ("400 Bad Request", "application/json", r#"{"error":"Send action=list, action=create with label and code, or action=revoke with id and code."}"#.to_owned()),
                            }
                        }
                        (Some(account), "/api/account/sessions/revoke") => {
                            match accounts.revoke_sessions(&account.email).await {
                                Ok(ended) => {
                                    tracing::info!(rider = %log_id(&account.email), ended, "sessions_revoked");
                                    ("200 OK", "application/json", serde_json::json!({"signed_out_devices": ended}).to_string())
                                }
                                // Not saved: don't claim every device is signed out.
                                Err(_) => ("500 Internal Server Error", "application/json", r#"{"error":"Signing out everywhere couldn't be completed. Please try again."}"#.to_owned()),
                            }
                        }
                        (Some(account), "/api/account/export") => {
                            // A current authenticator code is needed: a stolen
                            // sign-in alone must not be enough to take everything.
                            let code = payload.get("code").and_then(|value| value.as_str()).unwrap_or("");
                            match accounts.confirm_code(&account.email, code).await {
                                Err(error) => {
                                    let (status, message) = error.status_and_message();
                                    (status, "application/json", serde_json::json!({"error": message}).to_string())
                                }
                                Ok(()) => {
                                    let email = &account.email;
                                    let memory = match vapi_agent_state.memory.as_deref() {
                                        Some(memory) => serde_json::to_value(memory.profile(email).await).unwrap_or_default(),
                                        None => serde_json::Value::Null,
                                    };
                                    let paddock = match vapi_agent_state.garage.as_deref() {
                                        Some(store) => serde_json::to_value(store.get(email).await).unwrap_or_default(),
                                        None => serde_json::Value::Null,
                                    };
                                    tracing::info!(rider = %log_id(email), "account_exported");
                                    let export = serde_json::json!({
                                        "exported_at_unix": now_unix(),
                                        "about": "Everything Surface stores about your account. Ride routes are kept only on your devices and are not here. Your password and authenticator secret are never exported. Developer keys are listed by name and dates only: Surface does not keep the keys themselves.",
                                        "account": accounts.export_profile(email).await,
                                        "what_marie_remembers": memory,
                                        "paddock_and_gear": paddock,
                                        "rides": ride_store.list(email).await,
                                        "community_posts": meetup_board.posted_by(email).await,
                                        "ride_thread_messages": meetup_board.updates_by(email).await,
                                        "connected_accounts": meetup_board.accounts_of(email).await,
                                        "clubs_you_listed": meetup_board.clubs_added_by(email).await,
                                        // What the rider sees in Settings: name, made date, last-used day. Only a digest of a key is stored, and it stays out.
                                        "developer_keys": dev_keys.list(email).await,
                                    });
                                    ("200 OK", "application/json", export.to_string())
                                }
                            }
                        }
                        _ => ("404 Not Found", "application/json", r#"{"error":"not found"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/actions") {
                    // "What Marie did" in the app: the rider's recent actions, and undoing one.
                    let account = match bearer.as_deref() {
                        Some(token) => accounts.authenticate(token).await,
                        None => None,
                    };
                    match account {
                        None => ("401 Unauthorized", "application/json", r#"{"error":"Sign in to see what Marie did."}"#.to_owned()),
                        Some(account) if request_line.starts_with("POST /api/actions/undo") => {
                            let payload = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                            let id = payload.get("id").and_then(|value| value.as_str()).unwrap_or("");
                            match (vapi_agent_state.actions.take_undo(&account.email, id), vapi_agent_state.memory.as_deref()) {
                                (None, _) => ("409 Conflict", "application/json", r#"{"error":"That can't be undone any more."}"#.to_owned()),
                                (Some(actions::Undo::ForgetFact(fact)), Some(memory)) => {
                                    memory.forget_exact(&account.email, &fact).await;
                                    ("200 OK", "application/json", r#"{"undone":true}"#.to_owned())
                                }
                                (Some(actions::Undo::RememberFacts(facts)), Some(memory)) => {
                                    for (text, source) in facts {
                                        memory.remember(&account.email, &text, source).await;
                                    }
                                    ("200 OK", "application/json", r#"{"undone":true}"#.to_owned())
                                }
                                // The music is on the rider's phone: the app carries this out itself.
                                (Some(actions::Undo::Media(control)), _) => ("200 OK", "application/json", serde_json::json!({"undone": true, "media_control": control}).to_string()),
                                // A record a developer key added. If the rider has since
                                // deleted it themselves there is nothing left to take out.
                                (Some(actions::Undo::RemoveRecord { bike_id, record_id }), _) => match vapi_agent_state.garage.as_deref() {
                                    Some(garage) => {
                                        let removed = garage.remove_record(&account.email, &bike_id, &record_id).await;
                                        ("200 OK", "application/json", serde_json::json!({"undone": true, "garage_changed": removed}).to_string())
                                    }
                                    None => ("503 Service Unavailable", "application/json", r#"{"error":"The garage is turned off on this server."}"#.to_owned()),
                                },
                                (Some(_), None) => ("503 Service Unavailable", "application/json", r#"{"error":"Memory is turned off on this server."}"#.to_owned()),
                            }
                        }
                        Some(account) => ("200 OK", "application/json", serde_json::json!({"actions": vapi_agent_state.actions.list(&account.email)}).to_string()),
                    }
                } else if request_line.starts_with("POST /api/memory") {
                    // "What Marie knows" in the app: list, or forget one fact / everything.
                    let account = match bearer.as_deref() {
                        Some(token) => accounts.authenticate(token).await,
                        None => None,
                    };
                    match (account, vapi_agent_state.memory.as_deref()) {
                        (None, _) => ("401 Unauthorized", "application/json", r#"{"error":"Sign in to see what Marie remembers."}"#.to_owned()),
                        (Some(_), None) => ("503 Service Unavailable", "application/json", r#"{"error":"Memory is turned off on this server."}"#.to_owned()),
                        (Some(account), Some(memory)) if request_line.starts_with("POST /api/memory/forget") => {
                            let payload = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                            if payload.get("all").and_then(|value| value.as_bool()) == Some(true) {
                                let removed = memory.forget(&account.email, "everything").await;
                                tracing::info!(removed, "memory_cleared_by_rider");
                                ("200 OK", "application/json", serde_json::json!({"removed": removed}).to_string())
                            } else if let Some(fact) = payload.get("fact").and_then(|value| value.as_str()) {
                                let removed = memory.forget_exact(&account.email, fact).await;
                                ("200 OK", "application/json", serde_json::json!({"removed": usize::from(removed)}).to_string())
                            } else {
                                ("400 Bad Request", "application/json", r#"{"error":"Send {\"fact\": ...} or {\"all\": true}."}"#.to_owned())
                            }
                        }
                        (Some(account), Some(memory)) => {
                            let mut listing = memory.recall(&account.email).await;
                            listing["facts"] = serde_json::json!(memory
                                .profile(&account.email)
                                .await
                                .facts
                                .iter()
                                .map(|fact| serde_json::json!({"text": fact.text, "source": fact.source, "learned_at_unix": fact.learned_at_unix}))
                                .collect::<Vec<_>>());
                            ("200 OK", "application/json", listing.to_string())
                        }
                    }
                } else if request_line.starts_with("POST /api/road/conditions")
                    || request_line.starts_with("POST /api/rides")
                    || request_line.starts_with("POST /api/places/")
                    || request_line.starts_with("POST /api/sensors/")
                    || request_line.starts_with("POST /api/nav/")
                    || request_line.starts_with("POST /api/traffic/")
                    || request_line.starts_with("POST /api/community/meetups")
                    || request_line.starts_with("POST /api/community/clubs")
                    || request_line.starts_with("POST /api/community/profile")
                {
                    // The Ride and Community pages. All of it needs a signed-in rider.
                    let account = match bearer.as_deref() {
                        Some(token) => accounts.authenticate(token).await,
                        None => None,
                    };
                    let payload = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                    let number = |key: &str| payload.get(key).and_then(|value| value.as_f64()).filter(|value| value.is_finite());
                    let position = match (number("latitude"), number("longitude")) {
                        (Some(lat), Some(lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => Some((lat, lon)),
                        _ => None,
                    };
                    let id = payload.get("id").and_then(|value| value.as_str()).unwrap_or("");
                    let bad = |message: &str| ("400 Bad Request", "application/json", serde_json::json!({"error": message}).to_string());
                    let ok = |value: serde_json::Value| ("200 OK", "application/json", value.to_string());
                    let path = request_line.split_whitespace().nth(1).unwrap_or("");
                    match (account, path, position) {
                        (None, _, _) => ("401 Unauthorized", "application/json", r#"{"error":"Sign in first."}"#.to_owned()),
                        (Some(_), "/api/road/conditions", Some((lat, lon))) => {
                            let radius_km = number("radius_km").unwrap_or(25.0).clamp(1.0, road_conditions::MAX_RADIUS_KM);
                            let mut report = road_conditions::nearby(lat, lon, radius_km).await;
                            let mut conditions = hazards.read().await.nearby_conditions(lat, lon, radius_km, now_unix());
                            conditions.append(&mut report.conditions);
                            report.conditions = conditions;
                            tracing::info!(count = report.conditions.len(), radius_km, "road_conditions");
                            ok(serde_json::to_value(&report).unwrap_or_default())
                        }
                        (Some(_), "/api/road/conditions", None) => bad("latitude and longitude are required"),
                        // The rider's own hazard sensors. A device posts what its sensors
                        // see; the reply says what to warn the rider about right now.
                        (Some(account), "/api/sensors/report", _) => match payload.get("report").cloned().map(serde_json::from_value::<sensors::SensorReport>) {
                            Some(Ok(report)) => {
                                let imperial = payload.get("unit").and_then(|value| value.as_str()) != Some("km");
                                let (now, position) = (now_unix(), report.position);
                                let mut hub = sensor_hub.write().await;
                                match hub.ingest(&account.email, report, now, imperial) {
                                    Ok(ingested) => {
                                        let snapshot = hub.snapshot(&account.email, now);
                                        drop(hub);
                                        // A confident sighting of something on the road is shared with
                                        // riders nearby as an anonymous hazard, like a rider's own report.
                                        if let Some(position) = position {
                                            let mut map = hazards.write().await;
                                            for seen in ingested.surface_to_share.iter().filter(|seen| seen.confidence >= 0.75) {
                                                let (latitude, longitude) = match position.heading_deg {
                                                    Some(heading) => route_safety::project(position.latitude, position.longitude, heading + f64::from(seen.bearing_deg), f64::from(seen.distance_m)),
                                                    None => (position.latitude, position.longitude),
                                                };
                                                map.report(route_safety::HazardReport { material: seen.material, latitude, longitude, confidence: seen.confidence, reported_at_unix: now, source: "sensor".to_owned() });
                                            }
                                        }
                                        if let Some(worst) = ingested.announce.first() {
                                            tracing::info!(rider = %log_id(&account.email), category = worst.category, kind = %worst.kind, severity = worst.severity, "sensor_alert");
                                        }
                                        ok(serde_json::json!({"announce": ingested.announce, "snapshot": snapshot}))
                                    }
                                    Err(message) => bad(&message),
                                }
                            }
                            _ => bad("Send {\"report\": {...}} in the documented sensor format."),
                        },
                        (Some(account), "/api/sensors/status", _) => ok(serde_json::to_value(sensor_hub.read().await.snapshot(&account.email, now_unix())).unwrap_or_default()),
                        // In-app navigation. Routes, and what is happening along them.
                        (Some(_), "/api/nav/route", Some(from)) => {
                            let to = match (number("to_latitude"), number("to_longitude")) {
                                (Some(lat), Some(lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => Some([lat, lon]),
                                _ => None,
                            };
                            let heading = payload.get("heading_deg").and_then(|value| value.as_f64()).filter(|value| value.is_finite());
                            match (to, payload.get("heading_deg").is_none_or(|value| value.is_null() || heading.is_some())) {
                                (None, _) => bad("to_latitude and to_longitude are required"),
                                (_, false) => bad("heading_deg must be a number of degrees"),
                                (Some(to), true) if road_conditions::distance_km(from.0, from.1, to[0], to[1]) > nav::MAX_TRIP_KM => bad("That trip is too long to navigate here."),
                                (Some(to), true) => {
                                    let request = nav::PlanRequest { from: [from.0, from.1], to, heading_deg: heading, avoid_highways: payload.get("avoid_highways").and_then(|value| value.as_bool()).unwrap_or(false) };
                                    match nav::plan(&request).await {
                                        Ok(reply) => ok(serde_json::to_value(&reply).unwrap_or_default()),
                                        Err(message) => ("502 Bad Gateway", "application/json", serde_json::json!({"error": message}).to_string()),
                                    }
                                }
                            }
                        }
                        (Some(_), "/api/nav/route", None) => bad("latitude and longitude are required"),
                        (Some(_), "/api/nav/updates", _) => {
                            let points: Option<Vec<nav::LatLon>> = payload.get("points").and_then(|value| value.as_array()).and_then(|list| {
                                list.iter().map(|pair| Some([pair.get(0)?.as_f64()?, pair.get(1)?.as_f64()?])).collect()
                            });
                            match points {
                                Some(points) if (2..=nav::MAX_UPDATE_POINTS).contains(&points.len()) && points.iter().all(|p| p[0].is_finite() && p[1].is_finite() && p[0].abs() <= 90.0 && p[1].abs() <= 180.0) => {
                                    // Rider-reported hazards cover the whole route: one search from its middle.
                                    let (lat, lon, radius_km) = nav::route_centre(&points);
                                    let riders = hazards.read().await.nearby_conditions(lat, lon, radius_km, now_unix());
                                    ok(serde_json::to_value(nav::updates_along(&points, riders).await).unwrap_or_default())
                                }
                                _ => bad("Send {\"points\": [[lat, lon], ...]} with 2 to 300 points."),
                            }
                        }
                        (Some(_), "/api/traffic/status", _) => ok(traffic::status()),
                        // Address search for the Ride page. The search goes out from
                        // the server, so the map service never sees the rider's device.
                        (Some(_), "/api/places/search", near) => match places::clean_query(payload.get("query").and_then(|value| value.as_str()).unwrap_or(""), 3) {
                            Err(message) => bad(&message),
                            Ok(query) => match places::search(&query, near).await {
                                Ok(found) => {
                                    tracing::info!(count = found.len(), "place_search");
                                    ok(serde_json::json!({"places": found}))
                                }
                                Err(message) => ("502 Bad Gateway", "application/json", serde_json::json!({"error": message}).to_string()),
                            },
                        },
                        // Type-ahead: called on every pause in typing, so it never answers
                        // with an error; a failed source is an empty list and a note.
                        (Some(_), "/api/places/suggest", near) => match places::clean_query(payload.get("query").and_then(|value| value.as_str()).unwrap_or(""), 2) {
                            Err(message) => bad(&message),
                            Ok(query) => {
                                let started = std::time::Instant::now();
                                let reply = places::suggest(&query, near).await;
                                tracing::info!(count = reply["suggestions"].as_array().map_or(0, Vec::len), ms = started.elapsed().as_millis() as u64, "place_suggest");
                                ok(reply)
                            }
                        },
                        // "Gas", "Food"...: the nearest places of a kind around the rider.
                        (Some(_), "/api/places/nearby", near) => {
                            let category = payload.get("category").and_then(|value| value.as_str()).unwrap_or("");
                            match (places::is_category(category), near) {
                                (false, _) => bad("category must be one of fuel, food, coffee, motorcycle, lodging, parking"),
                                (true, None) => bad("latitude and longitude are required"),
                                (true, Some(position)) => {
                                    let started = std::time::Instant::now();
                                    match places::nearby(category, position).await {
                                        Ok(found) => {
                                            tracing::info!(count = found.len(), category, ms = started.elapsed().as_millis() as u64, "place_nearby");
                                            ok(serde_json::json!({"places": found}))
                                        }
                                        Err(message) => ("502 Bad Gateway", "application/json", serde_json::json!({"error": message}).to_string()),
                                    }
                                }
                            }
                        }
                        (Some(_), "/api/places/route", Some(from)) => match (number("to_latitude"), number("to_longitude")) {
                            (Some(lat), Some(lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
                                let route = web_tools::road_route(from, (lat, lon)).await;
                                tracing::info!(found = route.is_some(), "place_route");
                                ok(serde_json::json!({"route": route}))
                            }
                            _ => bad("to_latitude and to_longitude are required"),
                        },
                        (Some(_), "/api/places/route", None) => bad("latitude and longitude are required"),
                        (Some(account), "/api/rides", _) => ok(serde_json::json!({"rides": ride_store.list(&account.email).await})),
                        (Some(account), "/api/rides/save", _) => match payload.get("ride").cloned().and_then(|ride| serde_json::from_value::<rides::Ride>(ride).ok()) {
                            None => bad("Send {\"ride\": ...}."),
                            Some(ride) => match ride_store.save(&account.email, ride).await {
                                Ok(()) => ok(serde_json::json!({"saved": true})),
                                Err(reason) => bad(&reason),
                            },
                        },
                        (Some(account), "/api/rides/delete", _) => ok(serde_json::json!({"deleted": ride_store.delete(&account.email, id).await})),
                        (Some(account), "/api/community/meetups", Some((lat, lon))) => {
                            let radius_km = number("radius_km").unwrap_or(150.0);
                            ok(serde_json::json!({"meetups": meetup_board.nearby(&account.email, lat, lon, radius_km, now_unix()).await}))
                        }
                        (Some(_), "/api/community/meetups", None) => bad("latitude and longitude are required"),
                        (Some(account), "/api/community/meetups/create", _) => match serde_json::from_value::<meetups::NewMeetup>(payload.clone()) {
                            Err(_) => bad("A title, a place, a position and a start time are required."),
                            Ok(new) => match meetup_board.create(&account.email, &account.name, new, now_unix()).await {
                                Ok(meetup) => {
                                    tracing::info!("meetup_posted");
                                    ok(serde_json::json!({"meetup": meetup}))
                                }
                                Err(reason) => bad(&reason),
                            },
                        },
                        (Some(account), "/api/community/meetups/going", _) => {
                            let going = payload.get("going").and_then(|value| value.as_bool()).unwrap_or(true);
                            match meetup_board.set_going(&account.email, id, going).await {
                                Some(meetup) => ok(serde_json::json!({"meetup": meetup})),
                                None => ("404 Not Found", "application/json", r#"{"error":"That post is no longer there."}"#.to_owned()),
                            }
                        }
                        // A ride's own thread, and the rider's connected accounts.
                        (Some(account), "/api/community/meetups/thread", _) => match meetup_board.thread(&account.email, id).await {
                            Some(thread) => ok(serde_json::json!({"thread": thread})),
                            None => ("404 Not Found", "application/json", r#"{"error":"That post is no longer there."}"#.to_owned()),
                        },
                        (Some(account), "/api/community/meetups/thread/post", _) => {
                            let text = payload.get("text").and_then(|value| value.as_str()).unwrap_or("");
                            match meetup_board.post_update(&account.email, &account.name, id, text, now_unix()).await {
                                Ok(thread) => {
                                    tracing::info!("ride_update_posted");
                                    ok(serde_json::json!({"thread": thread}))
                                }
                                Err(reason) => bad(&reason),
                            }
                        }
                        (Some(account), "/api/community/meetups/thread/delete", _) => {
                            let update_id = payload.get("update_id").and_then(|value| value.as_str()).unwrap_or("");
                            match meetup_board.delete_update(&account.email, id, update_id).await {
                                Some(thread) => ok(serde_json::json!({"thread": thread})),
                                None => ("404 Not Found", "application/json", r#"{"error":"That post is no longer there."}"#.to_owned()),
                            }
                        }
                        (Some(account), "/api/community/profile", _) => {
                            ok(serde_json::json!({"accounts": meetup_board.accounts_of(&account.email).await, "platforms": meetups::ACCOUNT_PLATFORMS}))
                        }
                        (Some(account), "/api/community/profile/save", _) => match payload.get("accounts").and_then(|value| value.as_object()) {
                            None => bad("Send {\"accounts\": {\"Instagram\": \"username\", ...}}."),
                            Some(wanted) => match meetup_board.save_accounts(&account.email, wanted).await {
                                Ok(accounts) => {
                                    tracing::info!(count = accounts.len(), "connected_accounts_saved");
                                    ok(serde_json::json!({"accounts": accounts}))
                                }
                                Err(reason) => bad(&reason),
                            },
                        },
                        (Some(account), "/api/community/clubs", Some((lat, lon))) => {
                            let radius_km = number("radius_km").unwrap_or(150.0);
                            ok(serde_json::json!({"clubs": meetup_board.clubs_nearby(&account.email, lat, lon, radius_km).await}))
                        }
                        (Some(_), "/api/community/clubs", None) => bad("latitude and longitude are required"),
                        (Some(account), "/api/community/clubs/create", _) => match serde_json::from_value::<meetups::NewClub>(payload.clone()) {
                            Err(_) => bad("A name and your location are required."),
                            Ok(new) => match meetup_board.add_club(&account.email, new, now_unix()).await {
                                Ok(club) => ok(serde_json::json!({"club": club})),
                                Err(reason) => bad(&reason),
                            },
                        },
                        (Some(account), "/api/community/clubs/follow", _) => {
                            let follow = payload.get("follow").and_then(|value| value.as_bool()).unwrap_or(true);
                            match meetup_board.follow_club(&account.email, id, follow).await {
                                Some(club) => ok(serde_json::json!({"club": club})),
                                None => ("404 Not Found", "application/json", r#"{"error":"That club is no longer listed."}"#.to_owned()),
                            }
                        }
                        (Some(account), "/api/community/clubs/delete", _) => ok(serde_json::json!({"deleted": meetup_board.remove_club(&account.email, id).await})),
                        (Some(account), "/api/community/meetups/delete", _) => ok(serde_json::json!({"deleted": meetup_board.delete(&account.email, id).await})),
                        _ => ("404 Not Found", "application/json", r#"{"error":"not found"}"#.to_owned()),
                    }
                } else if request_line.starts_with("GET /api/music/spotify/callback") {
                    // Spotify sends the rider's browser back here after they approve
                    // (or refuse). The `state` value says which rider started it.
                    let target = request_line.split_whitespace().nth(1).unwrap_or("");
                    let query = target.split_once('?').map(|(_, query)| query).unwrap_or("");
                    let value = |name: &str| {
                        query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name)
                            .map(|(_, value)| urlencoding::decode(value).map(|text| text.into_owned()).unwrap_or_default()).unwrap_or_default()
                    };
                    let outcome = match vapi_agent_state.music.as_deref() {
                        Some(music) if value("error").is_empty() => music.finish_spotify(&value("state"), &value("code")).await,
                        Some(_) => Err("Spotify wasn't connected: the request was declined.".to_owned()),
                        None => Err("Song identification is turned off on this server.".to_owned()),
                    };
                    // A plain page with no script: fixed text only, nothing from the request is shown.
                    let (heading, detail) = match &outcome {
                        Ok(()) => ("Spotify is connected", "Marie can now tell you what's playing. You can close this page and go back to Surface."),
                        Err(_) => ("Spotify wasn't connected", "Go back to Surface and try again from your account panel."),
                    };
                    if let Err(reason) = &outcome {
                        tracing::info!(reason = %reason, "spotify_connect_failed");
                    }
                    let page = format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Surface</title><body style=\"margin:0;min-height:100vh;display:grid;place-items:center;background:#0b0b0f;color:#f4f4f6;font:17px system-ui,sans-serif\"><main style=\"max-width:28rem;padding:24px;text-align:center\"><h1 style=\"font-size:24px\">{heading}</h1><p style=\"color:#a2a2b0\">{detail}</p><p><a href=\"/marie/\" style=\"color:#f4f4f6\">Back to Surface</a></p></main></body></html>");
                    ("200 OK", "text/html; charset=utf-8", page)
                } else if request_line.starts_with("POST /api/music/") {
                    // Song identification: connect Spotify, or hand in a recorded clip.
                    let payload = serde_json::from_slice::<serde_json::Value>(body).unwrap_or(serde_json::Value::Null);
                    let path = request_line.split_whitespace().nth(1).unwrap_or("");
                    match (&rider, vapi_agent_state.music.as_deref(), path) {
                        (None, _, _) => sign_in_first(),
                        (Some(_), None, _) => ("503 Service Unavailable", "application/json", r#"{"error":"Song identification is turned off on this server."}"#.to_owned()),
                        (Some(account), Some(music), "/api/music/status") => ("200 OK", "application/json", music.status(&account.email).await.to_string()),
                        (Some(account), Some(music), "/api/music/spotify/start") => match music.start_spotify(&account.email).await {
                            Ok(url) => ("200 OK", "application/json", serde_json::json!({"url": url}).to_string()),
                            Err(reason) => ("400 Bad Request", "application/json", serde_json::json!({"error": reason}).to_string()),
                        },
                        (Some(account), Some(music), "/api/music/spotify/disconnect") => {
                            ("200 OK", "application/json", serde_json::json!({"disconnected": music.disconnect_spotify(&account.email).await}).to_string())
                        }
                        (Some(account), Some(music), "/api/music/identify") => {
                            // The clip the phone recorded because Marie asked it to listen.
                            let session_id = payload.get("surface_session").and_then(|value| value.as_str()).unwrap_or("");
                            let mime = payload.get("mime").and_then(|value| value.as_str()).unwrap_or("audio/webm");
                            let clip = payload.get("audio_base64").and_then(|value| value.as_str())
                                .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok());
                            let answer = match clip {
                                None => serde_json::json!({"status": "no_answer", "message": "The recording didn't arrive intact. The rider can try again."}),
                                Some(clip) => match music.recognise(clip, mime).await {
                                    Ok(Some(song)) => serde_json::json!({"status": "ok", "source": "listening", "title": song.title, "artist": song.artist, "album": song.album}),
                                    Ok(None) => serde_json::json!({"status": "not_recognised", "message": "The song wasn't recognised. It may be too quiet, too noisy, or not in the catalogue."}),
                                    Err(reason) => serde_json::json!({"status": "unavailable", "message": reason}),
                                },
                            };
                            tracing::info!(status = %answer["status"].as_str().unwrap_or(""), "song_clip_checked");
                            match vapi_sessions.deliver_song(session_id, account, answer.clone()).await {
                                Ok(()) => ("200 OK", "application/json", answer.to_string()),
                                Err(_) => ("404 Not Found", "application/json", r#"{"error":"voice session not found"}"#.to_owned()),
                            }
                        }
                        _ => ("404 Not Found", "application/json", r#"{"error":"not found"}"#.to_owned()),
                    }
                } else if request_line.starts_with("GET /api/traffic/flow/") {
                    // Map traffic tiles for the Ride page. The page sends its sign-in token
                    // in the header (no token in the address) and turns the bytes into an image.
                    let reply = |status: &str, message: &str| (status.to_owned(), serde_json::json!({"error": message}).to_string());
                    let failed = match (&rider, traffic::parse_tile_path(&request_line)) {
                        (None, _) => Some(reply("401 Unauthorized", "Sign in first.")),
                        (_, _) if !traffic::flow_enabled() => Some(reply("404 Not Found", "Live traffic isn't turned on.")),
                        (_, None) => Some(reply("404 Not Found", "That tile doesn't exist.")),
                        (Some(_), Some(tile)) => match traffic::tile(tile).await {
                            Ok(png) => {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nCache-Control: private, max-age=60\r\nVary: Authorization\r\n{}Connection: close\r\n\r\n",
                                    png.len(),
                                    http_guard::SECURITY_HEADERS
                                );
                                socket.write_all(head.as_bytes()).await?;
                                socket.write_all(&png).await?;
                                return Ok(());
                            }
                            Err(_) => Some(reply("502 Bad Gateway", "Traffic isn't available right now.")),
                        },
                    };
                    let (status, body) = failed.unwrap_or_else(|| reply("500 Internal Server Error", "unreachable"));
                    let head = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n", body.len(), http_guard::SECURITY_HEADERS);
                    socket.write_all(head.as_bytes()).await?;
                    socket.write_all(body.as_bytes()).await?;
                    return Ok(());
                } else if request_line.starts_with("GET /api/bikes/") {
                    // Year -> make -> model dropdowns for adding a motorcycle.
                    let target = request_line.split_whitespace().nth(1).unwrap_or("");
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    let params: std::collections::HashMap<String, String> = query
                        .split('&')
                        .filter_map(|pair| pair.split_once('='))
                        .map(|(key, value)| (key.to_owned(), urlencoding::decode(&value.replace('+', " ")).map(|text| text.into_owned()).unwrap_or_default()))
                        .collect();
                    let year = params.get("year").and_then(|value| value.parse::<u16>().ok());
                    let unavailable = |reason: String| {
                        tracing::warn!(error = %reason, "bike_catalog_unavailable");
                        ("502 Bad Gateway", "application/json", serde_json::json!({"error": "The motorcycle list isn't available right now. Type the make and model instead."}).to_string())
                    };
                    match (path, year, params.get("make")) {
                        ("/api/bikes/years", _, _) => {
                            let years: Vec<u16> = (bike_catalog::FIRST_YEAR..=bike_catalog::last_year()).rev().collect();
                            ("200 OK", "application/json", serde_json::json!({"years": years}).to_string())
                        }
                        ("/api/bikes/makes", Some(year), _) if bike_catalog::year_is_offered(year) => match bike_catalog::makes(year).await {
                            Ok(makes) => ("200 OK", "application/json", serde_json::json!({"year": year, "makes": makes}).to_string()),
                            Err(reason) => unavailable(reason),
                        },
                        ("/api/bikes/models", Some(year), Some(make)) if bike_catalog::year_is_offered(year) => match bike_catalog::models(year, make).await {
                            Ok(models) => ("200 OK", "application/json", serde_json::json!({"year": year, "make": make, "models": models}).to_string()),
                            Err(reason) if reason.contains("vPIC") => unavailable(reason),
                            Err(reason) => ("400 Bad Request", "application/json", serde_json::json!({"error": reason}).to_string()),
                        },
                        // The maker's own page for a bike, where their official 360° view is.
                        ("/api/bikes/official", year, Some(make)) => {
                            let model = params.get("model").map(String::as_str).unwrap_or("");
                            let trim = params.get("trim").map(String::as_str).unwrap_or("");
                            ("200 OK", "application/json", serde_json::json!({"url": bike_catalog::view_360(year.unwrap_or(0), make, model, trim).await}).to_string())
                        }
                        _ => ("400 Bad Request", "application/json", r#"{"error":"Use /api/bikes/years, /api/bikes/makes?year=, or /api/bikes/models?year=&make=."}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/garage") {
                    // The Garage page: read the rider's paddock (bikes, logs, gear), or save it.
                    let account = match bearer.as_deref() {
                        Some(token) => accounts.authenticate(token).await,
                        None => None,
                    };
                    match (account, vapi_agent_state.garage.as_deref()) {
                        (None, _) => ("401 Unauthorized", "application/json", r#"{"error":"Sign in to save your garage."}"#.to_owned()),
                        (Some(_), None) => ("503 Service Unavailable", "application/json", r#"{"error":"The garage is turned off on this server."}"#.to_owned()),
                        (Some(account), Some(store)) if request_line.starts_with("POST /api/garage/save") => {
                            let paddock = serde_json::from_slice::<serde_json::Value>(&body)
                                .ok()
                                .and_then(|payload| payload.get("paddock").cloned())
                                .and_then(|paddock| serde_json::from_value::<garage::PaddockSave>(paddock).ok())
                                .map(garage::Paddock::from);
                            match paddock {
                                None => ("400 Bad Request", "application/json", r#"{"error":"Send {\"paddock\": ...}."}"#.to_owned()),
                                Some(paddock) => match store.replace(&account.email, paddock).await {
                                    Ok(saved) => {
                                        tracing::info!(bikes = saved.bikes.len(), gear = saved.gear.len(), "paddock_saved");
                                        ("200 OK", "application/json", serde_json::json!({"paddock": saved}).to_string())
                                    }
                                    Err(reason) => ("400 Bad Request", "application/json", serde_json::json!({"error": reason}).to_string()),
                                },
                            }
                        }
                        (Some(account), Some(store)) => {
                            ("200 OK", "application/json", serde_json::json!({"paddock": store.get(&account.email).await}).to_string())
                        }
                    }
                } else if request_line.starts_with("POST /api/voice/vapi/") {
                    // Phone-side Vapi session management; requires a signed-in rider.
                    let account = match bearer.as_deref() {
                        Some(token) => accounts.authenticate(token).await,
                        None => None,
                    };
                    let payload = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                    let session_id = payload.get("surface_session").and_then(|value| value.as_str()).unwrap_or("").to_owned();
                    let not_found = || ("404 Not Found", "application/json", r#"{"error":"voice session not found"}"#.to_owned());
                    match account {
                        None => ("401 Unauthorized", "application/json", r#"{"error":"Sign in to use the voice assistant."}"#.to_owned()),
                        Some(account) if request_line.starts_with("POST /api/voice/vapi/session") => {
                            let id = vapi_sessions.open(account.clone()).await;
                            if let Some(context) = payload.get("context").filter(|context| context.is_object()) {
                                let _ = vapi_sessions.set_context(&id, &account, context.clone()).await;
                            }
                            // The apps get the assistant id and Vapi *public* key from here,
                            // so no Vapi key is built into them. The private key never leaves the server.
                            let assistant_id = env::var("VAPI_ASSISTANT_ID").unwrap_or_default();
                            let public_key = env::var("VAPI_PUBLIC_KEY").unwrap_or_default();
                            // Fills {{rider_memory}} at the end of Marie's instructions.
                            let rider_memory = match &vapi_agent_state.memory {
                                Some(memory) => memory.prompt_text(&account.email).await,
                                None => String::new(),
                            };
                            // The rider is about to talk: warm Marie's prompt cache.
                            marie_llm::prewarm();
                            tracing::info!("vapi_session_opened");
                            (
                                "200 OK",
                                "application/json",
                                serde_json::json!({
                                    "surface_session": id,
                                    "assistant_id": assistant_id,
                                    "public_key": public_key,
                                    "signed_in_as": account.name,
                                    "first_name": live::first_name(&account.name).unwrap_or_default(),
                                    "rider_memory": rider_memory,
                                })
                                .to_string(),
                            )
                        }
                        Some(account) if request_line.starts_with("POST /api/voice/vapi/context") => {
                            let context = payload.get("context").cloned().unwrap_or(serde_json::Value::Null);
                            match vapi_sessions.set_context(&session_id, &account, context).await {
                                Ok(()) => ("200 OK", "application/json", r#"{"accepted":true}"#.to_owned()),
                                Err(_) => not_found(),
                            }
                        }
                        Some(account) if request_line.starts_with("POST /api/voice/vapi/commands") => {
                            match vapi_sessions.take_commands(&session_id, &account).await {
                                Ok(commands) => ("200 OK", "application/json", serde_json::json!({"commands": commands}).to_string()),
                                Err(_) => not_found(),
                            }
                        }
                        Some(account) if request_line.starts_with("POST /api/voice/vapi/reply") => {
                            // The phone's answer to something Marie asked it (what's
                            // playing, the next turn, its notifications). The tool
                            // that asked rebuilds it field by field; nothing is kept.
                            let request_id = payload.get("request_id").and_then(serde_json::Value::as_str).unwrap_or("");
                            let result = payload.get("result").cloned().unwrap_or(serde_json::Value::Null);
                            match vapi_sessions.deliver_reply(&session_id, &account, request_id, result).await {
                                Ok(true) => ("200 OK", "application/json", r#"{"delivered":true}"#.to_owned()),
                                _ => not_found(),
                            }
                        }
                        Some(account) if request_line.starts_with("POST /api/voice/vapi/end") => {
                            vapi_sessions.close(&session_id, &account).await;
                            ("200 OK", "application/json", r#"{"accepted":true}"#.to_owned())
                        }
                        Some(_) => ("404 Not Found", "application/json", r#"{"error":"not found"}"#.to_owned()),
                    }
                } else if request_line.starts_with("GET / ") && !same_machine {
                    // The bare address has no page of its own for visitors: send them to the app.
                    // (The developer dashboard below is only for the server's own machine.)
                    ("200 OK", "text/html; charset=utf-8", ROOT_HTML.to_owned())
                } else if request_line.starts_with("GET /voice-test") && !same_machine {
                    // Developer pages: only for someone on the server's own machine.
                    ("404 Not Found", "application/json", r#"{"error":"not found"}"#.to_owned())
                } else if request_line.starts_with("GET / ") {
                    ("200 OK", "text/html; charset=utf-8", ui::DASHBOARD_HTML.to_owned())
                } else if request_line.starts_with("GET /voice-test") {
                    ("200 OK", "text/html; charset=utf-8", ui::VOICE_TEST_HTML.replace("data-same-machine=\"unknown\"", &format!("data-same-machine=\"{same_machine}\"")))
                } else if request_line.starts_with("GET /health") {
                    ("200 OK", "application/json", r#"{"status":"ok"}"#.to_owned())
                } else if request_line.starts_with("GET /version") {
                    let build_timestamp_unix = build_info::build_timestamp_unix();
                    let build_time_utc = build_info::format_utc(build_timestamp_unix);
                    (
                        "200 OK",
                        "application/json",
                        serde_json::json!({
                            "build_timestamp_unix": build_timestamp_unix,
                            "build_time_utc": build_time_utc,
                        })
                        .to_string(),
                    )
                } else if request_line.starts_with("GET /api/frame") || request_line.starts_with("GET /api/alert-audio") {
                    // A rider's own latest ride frame, never anyone else's.
                    match &rider {
                        None => sign_in_first(),
                        Some(account) => {
                            let frames = latest.read().await;
                            // A Coyote alert ("*") is for everyone; it carries no rider data.
                            let frame = frames.get(&account.email).or_else(|| frames.get("*")).cloned();
                            if request_line.starts_with("GET /api/frame") {
                                ("200 OK", "application/json", frame.unwrap_or_else(|| serde_json::json!({"type":"hud_frame","status":"waiting"})).to_string())
                            } else {
                                let audio = frame.and_then(|value| value.get("audio_pcm_base64").cloned()).unwrap_or(serde_json::Value::Null);
                                ("200 OK", "application/json", serde_json::json!({"pcm_base64": audio}).to_string())
                            }
                        }
                    }
                } else if request_line.starts_with("POST /api/community/search") {
                    let Ok(search) = serde_json::from_slice::<community::RideSearch>(&body) else {
                        return Err("invalid community search".into());
                    };
                    tracing::info!(country = %search.country, radius_km = search.radius_km, "community_search");
                    ("200 OK", "application/json", serde_json::to_string(&community::search(search))?)
                } else if request_line.starts_with("POST /coyote/webhook") {
                    let signature = header("X-Coyote-Signature").unwrap_or_default();
                    let secret = coyote::webhook_secret()?;
                    if !coyote::verify_coyote_signature(&body, &signature, &secret) {
                        ("401 Unauthorized", "application/json", r#"{"error":"invalid signature"}"#.to_owned())
                    } else {
                        let alert = coyote::validate_alert(serde_json::from_slice(&body)?)?;
                        let message = format!("Coyote alert: {} in {} meters. Reduce speed and ride safely.", alert.kind.replace('_', " "), alert.distance_m.round());
                        let audio_error = match alert_audio::generate_spoken_alert(&message).await {
                            Ok(audio) => { latest.write().await.insert("*".to_owned(), serde_json::json!({"type":"coyote_alert","alert":alert,"audio_pcm_base64":base64::engine::general_purpose::STANDARD.encode(audio)})); None },
                            Err(error) => Some(error.to_string()),
                        };
                        let response = serde_json::json!({"accepted": audio_error.is_none(), "audio_error": audio_error});
                        ("200 OK", "application/json", response.to_string())
                    }
                } else if (request_line.starts_with("GET /api/hazards/nearby") || request_line.starts_with("POST /api/hazards/report") || request_line.starts_with("POST /frame")) && rider.is_none() {
                    // Ride data and hazard reports come only from signed-in riders.
                    sign_in_first()
                } else if request_line.starts_with("GET /api/hazards/nearby") {
                    let query = request_line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|path| path.split_once('?'))
                        .map(|(_, query)| query)
                        .unwrap_or("");
                    let params: std::collections::HashMap<String, String> = query
                        .split('&')
                        .filter_map(|pair| pair.split_once('='))
                        .map(|(key, value)| (key.to_owned(), value.to_owned()))
                        .collect();
                    let lat = params.get("lat").and_then(|value| value.parse::<f64>().ok());
                    let lon = params.get("lon").and_then(|value| value.parse::<f64>().ok());
                    let heading = params.get("heading").and_then(|value| value.parse::<f64>().ok());
                    match (lat, lon) {
                        (Some(lat), Some(lon)) => {
                            let now = now_unix();
                            let nearby = hazards.read().await.relevant_alerts(lat, lon, heading, now);
                            tracing::info!(hazard_count = nearby.len(), "hazard_query");
                            ("200 OK", "application/json", serde_json::json!({"hazards": nearby}).to_string())
                        }
                        _ => ("400 Bad Request", "application/json", r#"{"error":"lat and lon query parameters are required"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/hazards/report") {
                    #[derive(serde::Deserialize)]
                    struct HazardReportRequest {
                        latitude: f64,
                        longitude: f64,
                        material: surface::SurfaceMaterial,
                        confidence: f32,
                    }
                    match serde_json::from_slice::<HazardReportRequest>(&body) {
                        Ok(payload)
                            if payload.latitude.is_finite()
                                && payload.longitude.is_finite()
                                && payload.latitude.abs() <= 90.0
                                && payload.longitude.abs() <= 180.0
                                && payload.confidence.is_finite()
                                && (0.0..=1.0).contains(&payload.confidence) =>
                        {
                            hazards.write().await.report(route_safety::HazardReport {
                                material: payload.material,
                                latitude: payload.latitude,
                                longitude: payload.longitude,
                                confidence: payload.confidence,
                                reported_at_unix: now_unix(),
                                source: "community".to_owned(),
                            });
                            tracing::info!(material = ?payload.material, "hazard_report");
                            ("200 OK", "application/json", r#"{"accepted":true}"#.to_owned())
                        }
                        _ => ("400 Bad Request", "application/json", r#"{"error":"invalid hazard report"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/auth/register") {
                    match serde_json::from_slice::<auth::RegisterRequest>(&body) {
                        Ok(payload) => match accounts.register(payload).await {
                            Ok(response) => {
                                tracing::info!(rider = %log_id(&response.account.email), "auth_register");
                                ("200 OK", "application/json", serde_json::to_string(&response)?)
                            }
                            Err(error) => {
                                let (status, message) = error.status_and_message();
                                (status, "application/json", serde_json::json!({"error": message}).to_string())
                            }
                        },
                        Err(_) => ("400 Bad Request", "application/json", r#"{"error":"invalid registration request"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/auth/mfa/enroll/confirm") {
                    match serde_json::from_slice::<auth::ConfirmEnrollmentRequest>(&body) {
                        Ok(payload) => match accounts.confirm_enrollment(payload).await {
                            Ok(response) => {
                                tracing::info!(rider = %log_id(&response.account.email), "auth_mfa_enrolled");
                                ("200 OK", "application/json", serde_json::to_string(&response)?)
                            }
                            Err(error) => {
                                let (status, message) = error.status_and_message();
                                (status, "application/json", serde_json::json!({"error": message}).to_string())
                            }
                        },
                        Err(_) => ("400 Bad Request", "application/json", r#"{"error":"invalid enrollment confirmation request"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/auth/login") {
                    match serde_json::from_slice::<auth::LoginRequest>(&body) {
                        Ok(payload) => match accounts.login(payload).await {
                            Ok(response) => {
                                tracing::info!("auth_login_password_ok");
                                ("200 OK", "application/json", serde_json::to_string(&response)?)
                            }
                            Err(error) => {
                                let (status, message) = error.status_and_message();
                                (status, "application/json", serde_json::json!({"error": message}).to_string())
                            }
                        },
                        Err(_) => ("400 Bad Request", "application/json", r#"{"error":"invalid login request"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/auth/mfa/verify") {
                    match serde_json::from_slice::<auth::VerifyMfaRequest>(&body) {
                        Ok(payload) => match accounts.verify_login_mfa(payload).await {
                            Ok(response) => {
                                tracing::info!(rider = %log_id(&response.account.email), "auth_login_complete");
                                ("200 OK", "application/json", serde_json::to_string(&response)?)
                            }
                            Err(error) => {
                                let (status, message) = error.status_and_message();
                                (status, "application/json", serde_json::json!({"error": message}).to_string())
                            }
                        },
                        Err(_) => ("400 Bad Request", "application/json", r#"{"error":"invalid MFA verification request"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/auth/password/reset") {
                    match serde_json::from_slice::<auth::ResetPasswordRequest>(&body) {
                        Ok(payload) => match {
                            let reset_email = auth::normalize_email(&payload.email);
                            accounts.reset_password(payload).await.map(|response| (response, reset_email))
                        } {
                            Ok((response, reset_email)) => {
                                // Whoever held the old password may have made developer keys: they stop too.
                                if let Some(email) = reset_email {
                                    match dev_keys.revoke_all(&email).await {
                                        Ok(revoked) if revoked > 0 => tracing::info!(rider = %log_id(&email), revoked, "developer_keys_revoked_on_reset"),
                                        Ok(_) => {}
                                        Err(_) => tracing::error!(rider = %log_id(&email), "developer_keys_not_revoked_on_reset"),
                                    }
                                }
                                tracing::info!(setup_required = response.setup_required, "auth_password_reset");
                                ("200 OK", "application/json", serde_json::to_string(&response)?)
                            }
                            Err(error) => {
                                tracing::info!("auth_password_reset_refused");
                                let (status, message) = error.status_and_message();
                                (status, "application/json", serde_json::json!({"error": message}).to_string())
                            }
                        },
                        Err(_) => ("400 Bad Request", "application/json", r#"{"error":"invalid password reset request"}"#.to_owned()),
                    }
                } else if request_line.starts_with("POST /api/auth/logout") {
                    accounts.logout(bearer.as_deref().unwrap_or("")).await;
                    ("200 OK", "application/json", r#"{"accepted":true}"#.to_owned())
                } else if request_line.starts_with("POST /frame") {
                    let rider_email = rider.as_ref().map(|account| account.email.clone()).unwrap_or_default();
                    let Ok(input) = serde_json::from_slice::<hud::HudInput>(&body) else {
                        return Err("invalid ride frame".into());
                    };
                    let gps_lat = input.gps.latitude;
                    let gps_lon = input.gps.longitude;
                    let heading = input.gps.heading_deg;
                    let frame_timestamp = input.timestamp_unix;
                    let frame = hud::render(input);
                    if let Some(alert) = &frame.surface_hazard {
                        let (hazard_lat, hazard_lon) = match heading {
                            Some(bearing) => route_safety::project(gps_lat, gps_lon, bearing, alert.distance_m as f64),
                            None => (gps_lat, gps_lon),
                        };
                        hazards.write().await.report(route_safety::HazardReport {
                            material: alert.material,
                            latitude: hazard_lat,
                            longitude: hazard_lon,
                            confidence: alert.confidence,
                            reported_at_unix: frame_timestamp,
                            source: "self-report".to_owned(),
                        });
                    }
                    hazards.write().await.prune(frame_timestamp);
                    let nearby = hazards.read().await.relevant_alerts(gps_lat, gps_lon, heading, frame_timestamp);
                    let frame = frame.with_nearby_hazards(nearby);
                    tracing::debug!(
                        speed_limit_kmh = ?frame.speed_limit_kmh,
                        nearby_hazard_count = frame.nearby_hazards.len(),
                        proximity_alert = ?frame.proximity_alert.as_ref().map(|a| &a.severity),
                        coyote_alert = frame.coyote_alert.is_some(),
                        navigation_provider = ?frame.navigation_provider,
                        "ride_frame"
                    );
                    let packet = hud_transport::encode_phone(&frame);
                    {
                        let mut frames = latest.write().await;
                        // Riders who stopped sending frames long ago are dropped.
                        if frames.len() > 5_000 {
                            let cutoff = now_unix() - 3_600;
                            frames.retain(|_, packet| packet.pointer("/frame/timestamp_unix").and_then(|value| value.as_i64()).unwrap_or(i64::MAX) > cutoff);
                        }
                        frames.insert(rider_email.clone(), packet.clone());
                    }

                    let spoken_text = spoken_alert_text(&frame);
                    let should_speak = {
                        let mut guard = last_spoken.write().await;
                        let changed = guard.get(&rider_email) != Some(&spoken_text);
                        guard.insert(rider_email.clone(), spoken_text.clone());
                        changed
                    };
                    if should_speak {
                        if let Some(message) = spoken_text {
                            let latest = Arc::clone(&latest);
                            tokio::spawn(async move {
                                match alert_audio::generate_spoken_alert(&message).await {
                                    Ok(audio) => {
                                        let encoded = base64::engine::general_purpose::STANDARD.encode(audio);
                                        let mut guard = latest.write().await;
                                        if let Some(serde_json::Value::Object(map)) = guard.get_mut(&rider_email) {
                                            map.insert("audio_pcm_base64".to_owned(), serde_json::Value::String(encoded));
                                        }
                                    }
                                    Err(error) => eprintln!("Spoken alert failed: {error}"),
                                }
                            });
                        }
                    }

                    ("200 OK", "application/json", packet.to_string())
                } else {
                    ("404 Not Found", "application/json", r#"{"error":"not found"}"#.to_owned())
                };
                let response = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n{response_body}", response_body.len(), http_guard::SECURITY_HEADERS);
                socket.write_all(response.as_bytes()).await?;
                Ok(())
            }
            .instrument(tracing::info_span!("hud_request"))
            .await;
            if let Err(error) = result {
                // A request that couldn't be handled (bad JSON and the like)
                // still gets an answer; the detail stays in the log.
                tracing::warn!(error = %error, "request_failed");
                let reply = r#"{"error":"That request couldn't be processed."}"#;
                let head = format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n{reply}", reply.len(), http_guard::SECURITY_HEADERS);
                let _ = socket.write_all(head.as_bytes()).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_destination_is_rejected_before_network_call() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let result = runtime.block_on(navigate_to("  "));
        assert!(matches!(result, Err(NavigationError::MissingLocation)));
    }
}
