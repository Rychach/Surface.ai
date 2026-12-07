//! "What song is this?" Two ways to answer, tried in this order:
//!
//! 1. **The rider's Spotify account.** Once the rider has connected Spotify,
//!    the server asks Spotify what is playing on their account. Instant and
//!    exact. Needs `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET`.
//! 2. **Listening.** The app records a few seconds through the microphone
//!    and the server sends that clip to a recognition service (AudD). Works
//!    for any music the microphone can hear. Needs `AUDD_API_TOKEN`.
//!
//! Without those settings each way simply reports that it isn't set up.
//!
//! What is kept: one Spotify refresh token per rider, in the encrypted store
//! (`HUD_MUSIC_PATH`, default `data/music.json`). It only allows reading
//! what is playing. Audio clips are never stored: a clip is sent to the
//! recognition service and dropped. A clip is only ever recorded because the
//! rider asked what song is playing.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};

/// Read-only: what is playing, and on which device. Nothing can be changed.
const SPOTIFY_SCOPES: &str = "user-read-currently-playing user-read-playback-state";
/// How long a rider has to finish connecting after pressing "Connect Spotify".
const CONNECT_WINDOW: Duration = Duration::from_secs(600);
/// How long the voice path waits on each Spotify request before giving up on
/// it and listening through the microphone instead (the client allows 12 s).
const SPOTIFY_VOICE_TIMEOUT: Duration = Duration::from_secs(3);
/// The longest clip accepted for recognition, as bytes of audio.
pub const MAX_CLIP_BYTES: usize = 180 * 1024;

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(12)).user_agent("surface-app").build().unwrap_or_default()
});

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SpotifyLink {
    refresh_token: String,
}

/// A song, however it was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// `spotify` or `listening`.
    pub source: &'static str,
}

pub struct MusicService {
    path: Option<PathBuf>,
    public_base_url: String,
    spotify: Option<(String, String)>,
    audd_token: Option<String>,
    links: RwLock<HashMap<String, SpotifyLink>>,
    /// Short-lived access tokens, per rider.
    access: Mutex<HashMap<String, (String, Instant)>>,
    /// Connections in progress: the random `state` sent to Spotify -> rider.
    pending: Mutex<HashMap<String, (String, Instant)>>,
}

fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
}

impl MusicService {
    pub async fn load(path: PathBuf) -> Self {
        let links = crate::secure_store::load_json_or_exit(&path, "the music links file");
        Self {
            path: Some(path),
            public_base_url: setting("PUBLIC_BASE_URL").unwrap_or_else(|| "https://surface-marie.fly.dev".to_owned()),
            spotify: setting("SPOTIFY_CLIENT_ID").zip(setting("SPOTIFY_CLIENT_SECRET")),
            audd_token: setting("AUDD_API_TOKEN"),
            links: RwLock::new(links),
            access: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn for_tests(spotify: bool, listening: bool) -> Self {
        Self {
            path: None,
            public_base_url: "https://surface.example".to_owned(),
            spotify: spotify.then(|| ("client-id".to_owned(), "client-secret".to_owned())),
            audd_token: listening.then(|| "token".to_owned()),
            links: RwLock::new(HashMap::new()),
            access: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn spotify_configured(&self) -> bool {
        self.spotify.is_some()
    }

    pub fn listening_configured(&self) -> bool {
        self.audd_token.is_some()
    }

    pub async fn spotify_connected(&self, email: &str) -> bool {
        self.links.read().await.contains_key(&email.to_lowercase())
    }

    /// What the page shows in its Music section.
    pub async fn status(&self, email: &str) -> Value {
        json!({
            "spotify_available": self.spotify_configured(),
            "spotify_connected": self.spotify_connected(email).await,
            "listening_available": self.listening_configured(),
        })
    }

    fn redirect_uri(&self) -> String {
        format!("{}/api/music/spotify/callback", self.public_base_url.trim_end_matches('/'))
    }

    /// The Spotify page to send the rider to, to approve read-only access.
    pub async fn start_spotify(&self, email: &str) -> Result<String, String> {
        let (client_id, _) = self.spotify.as_ref().ok_or("Spotify isn't set up on this server yet.")?;
        let mut bytes = [0u8; 24];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
        let state = hex::encode(bytes);
        {
            let mut pending = self.pending.lock().await;
            pending.retain(|_, (_, started)| started.elapsed() < CONNECT_WINDOW);
            pending.insert(state.clone(), (email.to_lowercase(), Instant::now()));
        }
        Ok(format!(
            "https://accounts.spotify.com/authorize?response_type=code&client_id={}&scope={}&redirect_uri={}&state={state}",
            urlencoding::encode(client_id),
            urlencoding::encode(SPOTIFY_SCOPES),
            urlencoding::encode(&self.redirect_uri()),
        ))
    }

    /// Spotify sends the rider back here. `state` must be one this server
    /// issued in the last few minutes; it says which rider is connecting, so
    /// nobody can attach their Spotify account to someone else's Surface account.
    pub async fn finish_spotify(&self, state: &str, code: &str) -> Result<(), String> {
        let (client_id, client_secret) = self.spotify.as_ref().ok_or("Spotify isn't set up on this server yet.")?;
        let email = {
            let mut pending = self.pending.lock().await;
            match pending.remove(state) {
                Some((email, started)) if started.elapsed() < CONNECT_WINDOW => email,
                _ => return Err("That connection attempt has expired. Start again from Surface.".to_owned()),
            }
        };
        if code.is_empty() || code.len() > 2_000 {
            return Err("Spotify didn't approve the connection.".to_owned());
        }
        let redirect_uri = self.redirect_uri();
        let reply = CLIENT
            .post("https://accounts.spotify.com/api/token")
            .basic_auth(client_id, Some(client_secret))
            .form(&[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri.as_str())])
            .send()
            .await
            .map_err(|_| "Spotify couldn't be reached. Try again.".to_owned())?;
        if !reply.status().is_success() {
            tracing::warn!(status = %reply.status(), "spotify_connect_refused");
            return Err("Spotify refused the connection. Try again.".to_owned());
        }
        let tokens: Value = reply.json().await.map_err(|_| "Spotify's reply couldn't be read.".to_owned())?;
        let refresh_token = tokens.get("refresh_token").and_then(Value::as_str).ok_or("Spotify's reply was incomplete.")?.to_owned();
        if let (Some(access), Some(seconds)) = (tokens.get("access_token").and_then(Value::as_str), tokens.get("expires_in").and_then(Value::as_u64)) {
            self.access.lock().await.insert(email.clone(), (access.to_owned(), Instant::now() + Duration::from_secs(seconds.saturating_sub(60))));
        }
        self.links.write().await.insert(email, SpotifyLink { refresh_token });
        self.save().await;
        Ok(())
    }

    pub async fn disconnect_spotify(&self, email: &str) -> bool {
        let email = email.to_lowercase();
        self.access.lock().await.remove(&email);
        let removed = self.links.write().await.remove(&email).is_some();
        if removed {
            self.save().await;
        }
        removed
    }

    async fn access_token(&self, email: &str) -> Option<String> {
        if let Some((token, good_until)) = self.access.lock().await.get(email) {
            if Instant::now() < *good_until {
                return Some(token.clone());
            }
        }
        let (client_id, client_secret) = self.spotify.as_ref()?;
        let refresh_token = self.links.read().await.get(email)?.refresh_token.clone();
        let reply = CLIENT
            .post("https://accounts.spotify.com/api/token")
            .basic_auth(client_id, Some(client_secret))
            .form(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token.as_str())])
            .timeout(SPOTIFY_VOICE_TIMEOUT)
            .send()
            .await
            .ok()?;
        if reply.status().as_u16() == 400 || reply.status().as_u16() == 401 {
            // The rider withdrew access at Spotify: forget the link.
            tracing::info!("spotify_link_revoked");
            self.links.write().await.remove(email);
            self.save().await;
            return None;
        }
        let tokens: Value = reply.json().await.ok()?;
        let access = tokens.get("access_token").and_then(Value::as_str)?.to_owned();
        let seconds = tokens.get("expires_in").and_then(Value::as_u64).unwrap_or(3_600);
        // Spotify sometimes hands out a new refresh token; keep the newest.
        if let Some(newer) = tokens.get("refresh_token").and_then(Value::as_str) {
            self.links.write().await.insert(email.to_owned(), SpotifyLink { refresh_token: newer.to_owned() });
            self.save().await;
        }
        self.access.lock().await.insert(email.to_owned(), (access.clone(), Instant::now() + Duration::from_secs(seconds.saturating_sub(60))));
        Some(access)
    }

    /// What is playing on the rider's Spotify right now, if they connected it
    /// and something is playing.
    pub async fn now_playing(&self, email: &str) -> Option<Song> {
        let email = email.to_lowercase();
        let token = self.access_token(&email).await?;
        let reply = CLIENT.get("https://api.spotify.com/v1/me/player/currently-playing").bearer_auth(token).timeout(SPOTIFY_VOICE_TIMEOUT).send().await.ok()?;
        if reply.status().as_u16() != 200 {
            return None; // 204: nothing playing
        }
        spotify_song(&reply.json::<Value>().await.ok()?)
    }

    /// Names the song in a recorded clip, or `Ok(None)` when it isn't recognised.
    pub async fn recognise(&self, clip: Vec<u8>, mime: &str) -> Result<Option<Song>, String> {
        let token = self.audd_token.as_ref().ok_or("Listening for songs isn't set up on this server yet.")?;
        if clip.is_empty() || clip.len() > MAX_CLIP_BYTES {
            return Err("That recording is empty or too long.".to_owned());
        }
        // Only audio types a browser records in; nothing else is forwarded.
        let (mime, name) = match mime.split(';').next().unwrap_or("").trim() {
            "audio/mp4" | "audio/aac" | "audio/x-m4a" => ("audio/mp4", "clip.m4a"),
            "audio/ogg" => ("audio/ogg", "clip.ogg"),
            "audio/wav" | "audio/x-wav" => ("audio/wav", "clip.wav"),
            _ => ("audio/webm", "clip.webm"),
        };
        let file = reqwest::multipart::Part::bytes(clip).file_name(name).mime_str(mime).map_err(|_| "That recording couldn't be read.".to_owned())?;
        let form = reqwest::multipart::Form::new().text("api_token", token.clone()).part("file", file);
        let reply = CLIENT.post("https://api.audd.io/").multipart(form).send().await.map_err(|_| "The song service couldn't be reached.".to_owned())?;
        let answer: Value = reply.json().await.map_err(|_| "The song service's reply couldn't be read.".to_owned())?;
        if answer.get("status").and_then(Value::as_str) != Some("success") {
            tracing::warn!(code = ?answer.pointer("/error/error_code"), "song_recognition_failed");
            return Err("The song service couldn't check that clip.".to_owned());
        }
        Ok(recognised_song(&answer))
    }

    async fn save(&self) {
        let Some(path) = &self.path else { return };
        let Ok(snapshot) = serde_json::to_vec_pretty(&*self.links.read().await) else { return };
        crate::garage::write_private(path, snapshot).await;
    }
}

fn tidy(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect::<String>().trim().to_owned()
}

/// The track in Spotify's "currently playing" reply. `None` when it is
/// paused, an advert, or not a music track with a name.
fn spotify_song(reply: &Value) -> Option<Song> {
    if reply.get("is_playing").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let item = reply.get("item").filter(|item| !item.is_null())?;
    let title = tidy(item.get("name").and_then(Value::as_str)?);
    if title.is_empty() {
        return None;
    }
    // Tracks list artists; podcast episodes have a show.
    let artists: Vec<String> = item
        .get("artists")
        .and_then(Value::as_array)
        .map(|artists| artists.iter().filter_map(|artist| artist.get("name").and_then(Value::as_str)).map(tidy).filter(|name| !name.is_empty()).take(3).collect())
        .unwrap_or_default();
    let artist = if artists.is_empty() { tidy(item.pointer("/show/name").and_then(Value::as_str).unwrap_or("")) } else { artists.join(", ") };
    Some(Song { title, artist, album: tidy(item.pointer("/album/name").and_then(Value::as_str).unwrap_or("")), source: "spotify" })
}

/// The song in AudD's reply, if it recognised one.
fn recognised_song(answer: &Value) -> Option<Song> {
    let result = answer.get("result").filter(|result| !result.is_null())?;
    let title = tidy(result.get("title").and_then(Value::as_str)?);
    if title.is_empty() {
        return None;
    }
    Some(Song {
        title,
        artist: tidy(result.get("artist").and_then(Value::as_str).unwrap_or("")),
        album: tidy(result.get("album").and_then(Value::as_str).unwrap_or("")),
        source: "listening",
    })
}

/// Whether what the rider said is, in full, a "what song is this?" question,
/// so it can be answered without a round trip through the language model.
pub fn is_song_question(text: &str) -> bool {
    let words: Vec<String> = text.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|word| !word.is_empty()).map(str::to_owned).collect();
    let core: Vec<&str> = words.iter().map(String::as_str).filter(|word| !["marie", "hey", "okay", "ok", "please", "so", "um", "uh", "now", "right", "currently"].contains(word)).collect();
    let joined = core.join(" ");
    // Short questions only; "what song should I play for a road trip" is not one.
    if core.len() > 8 {
        return false;
    }
    const QUESTIONS: [&str; 16] = [
        "what song is this", "what's this song", "whats this song", "what is this song", "what song is playing", "what's playing", "whats playing", "what is playing",
        "what song is that", "what's that song", "whats that song", "name that song", "name this song", "what am i listening to", "who sings this", "what track is this",
    ];
    QUESTIONS.iter().any(|question| joined == *question || joined.strip_prefix(question).is_some_and(|rest| [" called", " on", " on spotify", " playing"].contains(&rest)))
        || matches!(joined.as_str(), "who is this by" | "who's this by" | "who sings this song" | "what's the name of this song" | "what is the name of this song" | "identify this song" | "shazam this")
}

/// The music control the rider asked for, when their whole turn is one:
/// "pause the music", "next song", "skip this". `None` for anything longer or
/// vaguer ("next", "play", "play some jazz"), which goes to the model.
pub fn media_command(text: &str) -> Option<&'static str> {
    let words: Vec<String> = text.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|word| !word.is_empty()).map(str::to_owned).collect();
    let core: Vec<&str> = words.iter().map(String::as_str).filter(|word| !["marie", "hey", "okay", "ok", "please", "can", "could", "you", "just", "now", "um", "uh"].contains(word)).collect();
    let joined = core.join(" ");
    const COMMANDS: [(&str, &[&str]); 4] = [
        ("pause", &["pause", "pause the music", "pause music", "pause the song", "pause this", "pause it", "pause the podcast", "pause my music", "stop the music", "stop music", "stop the song", "stop my music"]),
        ("play", &["resume", "resume the music", "resume music", "resume my music", "play the music", "play music", "play my music", "unpause", "unpause the music", "continue the music", "resume the podcast", "keep playing"]),
        ("next", &["next song", "next track", "skip", "skip this", "skip this song", "skip song", "skip the song", "skip this one", "skip this track", "skip track", "play the next song", "play next song", "next one", "change the song", "change song", "change this song", "go to the next song"]),
        ("previous", &["previous song", "previous track", "last song", "go back a song", "play the previous song", "play the last song", "go back to the last song", "back a song", "go back one song"]),
    ];
    COMMANDS.iter().find(|(_, phrases)| phrases.contains(&joined.as_str())).map(|(action, _)| *action)
}

/// What Marie says once the phone has answered a music command.
pub fn media_reply(action: &str, result: &Value) -> String {
    match result.get("status").and_then(Value::as_str) {
        Some("ok" | "sent_key" | "already_done") => match action {
            "pause" => "Paused.",
            "play" => "Playing.",
            "next" => "Skipped.",
            _ => "Going back.",
        }
        .to_owned(),
        Some("no_player") => "Nothing is playing.".to_owned(),
        // A refusal meant for the model is not something to read aloud.
        _ => result.get("message").and_then(Value::as_str).unwrap_or("I couldn't reach your music just now.").to_owned(),
    }
}

/// One spoken sentence for a song.
#[cfg(test)]
pub fn spoken(song: &Song) -> String {
    if song.artist.is_empty() {
        format!("That's {}.", song.title)
    } else {
        format!("That's {} by {}.", song.title, song.artist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_replies_become_a_song_only_when_music_is_playing() {
        let playing = json!({"is_playing": true, "item": {"name": "Example Song", "artists": [{"name": "First Artist"}, {"name": "Second Artist"}], "album": {"name": "Example Album"}}});
        let song = spotify_song(&playing).unwrap();
        assert_eq!((song.title.as_str(), song.artist.as_str(), song.album.as_str(), song.source), ("Example Song", "First Artist, Second Artist", "Example Album", "spotify"));
        assert_eq!(spotify_song(&json!({"is_playing": false, "item": {"name": "Paused"}})), None);
        assert_eq!(spotify_song(&json!({"is_playing": true, "item": null, "currently_playing_type": "ad"})), None, "an advert has no track");
        let episode = spotify_song(&json!({"is_playing": true, "item": {"name": "Episode 12", "show": {"name": "Example Podcast"}}})).unwrap();
        assert_eq!(episode.artist, "Example Podcast");
        assert_eq!(spoken(&song), "That's Example Song by First Artist, Second Artist.");
    }

    #[test]
    fn recognition_replies_become_a_song_or_nothing() {
        let found = recognised_song(&json!({"status": "success", "result": {"artist": "Example Artist", "title": "Example Song\n", "album": "Example Album"}})).unwrap();
        assert_eq!((found.title.as_str(), found.artist.as_str(), found.source), ("Example Song", "Example Artist", "listening"));
        assert_eq!(recognised_song(&json!({"status": "success", "result": null})), None, "music it doesn't know");
        assert_eq!(recognised_song(&json!({"status": "success", "result": {"title": ""}})), None);
        assert_eq!(spoken(&Song { title: "Untitled".into(), artist: String::new(), album: String::new(), source: "listening" }), "That's Untitled.");
    }

    #[test]
    fn song_questions_are_recognised_and_other_music_talk_is_not() {
        for question in ["What song is this?", "Hey Marie, what song is playing?", "What's playing right now?", "what's this song called", "Who sings this?", "What am I listening to?", "Marie, name that song.", "what song is this on Spotify"] {
            assert!(is_song_question(question), "'{question}' asks for the song");
        }
        for other in ["What song should I play for a road trip?", "Play some music.", "What's playing at the cinema tonight in Oakland and when does it start?", "What is this warning light?", "", "Who sings Bohemian Rhapsody?"] {
            assert!(!is_song_question(other), "'{other}' is something else");
        }
    }

    #[tokio::test]
    async fn connecting_spotify_is_tied_to_the_rider_who_started_it() {
        let music = MusicService::for_tests(true, false);
        let url = music.start_spotify("Rider@example.com").await.unwrap();
        assert!(url.starts_with("https://accounts.spotify.com/authorize?response_type=code&client_id=client-id&scope=user-read-currently-playing%20user-read-playback-state"));
        assert!(url.contains("redirect_uri=https%3A%2F%2Fsurface.example%2Fapi%2Fmusic%2Fspotify%2Fcallback"));
        assert!(!url.contains("client-secret"), "the secret never goes to the browser");
        // A made-up or reused state is refused before anything is sent to Spotify.
        assert!(music.finish_spotify("not-a-real-state", "code").await.is_err());
        assert!(!music.spotify_connected("rider@example.com").await);
        assert!(MusicService::for_tests(false, false).start_spotify("rider@example.com").await.is_err(), "not set up");
    }

    #[tokio::test]
    async fn without_settings_each_way_says_it_is_not_set_up() {
        let music = MusicService::for_tests(false, false);
        assert_eq!(music.status("rider@example.com").await, json!({"spotify_available": false, "spotify_connected": false, "listening_available": false}));
        assert_eq!(music.now_playing("rider@example.com").await, None);
        assert!(music.recognise(vec![1, 2, 3], "audio/webm").await.unwrap_err().contains("isn't set up"));
        let listening = MusicService::for_tests(false, true);
        assert!(listening.recognise(Vec::new(), "audio/webm").await.is_err(), "an empty clip is refused before any request");
        assert!(listening.recognise(vec![0; MAX_CLIP_BYTES + 1], "audio/webm").await.is_err(), "so is an oversized one");
    }

    #[test]
    fn music_commands_are_whole_requests_and_never_a_stray_word() {
        for (said, action) in [
            ("Pause the music", "pause"), ("Hey Marie, pause", "pause"), ("stop the music please", "pause"), ("Resume", "play"), ("play my music", "play"),
            ("Next song", "next"), ("Marie, skip this song", "next"), ("skip", "next"), ("can you change the song", "next"), ("Previous song.", "previous"), ("go back a song", "previous"),
        ] {
            assert_eq!(media_command(said), Some(action), "{said}");
        }
        // Too vague, or a real request for the model.
        for said in ["next", "play", "stop", "play some jazz", "skip the next gas station", "what's the next song on this album", "pause navigation", "back", "next turn"] {
            assert_eq!(media_command(said), None, "{said}");
        }
    }

    #[test]
    fn a_music_command_is_confirmed_in_a_word_or_explained() {
        assert_eq!(media_reply("pause", &json!({"status": "ok"})), "Paused.");
        assert_eq!(media_reply("next", &json!({"status": "sent_key"})), "Skipped.");
        assert_eq!(media_reply("previous", &json!({"status": "already_done"})), "Going back.");
        assert_eq!(media_reply("play", &json!({"status": "no_player"})), "Nothing is playing.");
        assert!(media_reply("next", &json!({"status": "unavailable", "message": "It works in the Surface app for Android."})).contains("Android"));
        assert_eq!(media_reply("next", &json!({"error": "Blocked: text written by someone else was just read."})), "I couldn't reach your music just now.");
    }
}
