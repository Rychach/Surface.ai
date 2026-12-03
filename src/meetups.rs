//! The community board: group rides and meetups that riders post on Surface
//! for other riders nearby.
//!
//! A rider posts a title, a time, a public meeting place (picked on the map)
//! and a few details; riders within range see it and can say they're going.
//! Only the host's first name is shown. Who is going is kept as a count: the
//! list of accounts never leaves the server.
//!
//! **Social links.** A post can carry up to three links to where the event
//! lives elsewhere: its Facebook event or page, an Instagram post or profile,
//! and a few other platforms riders organise on. Surface does not read those
//! sites (their terms and APIs don't allow it without each page's consent);
//! it shows the link, labelled with the platform worked out from the address.
//! Only https links to the hosts in `PLATFORMS` are accepted, so a post can't
//! be used to send riders to an arbitrary site.
//!
//! **Clubs.** Riders can also list a club, group or page (name, area, links)
//! for others nearby to follow; kept in a second file beside the first.
//!
//! Stored in one JSON file (`HUD_COMMUNITY_PATH`, default
//! `data/community.json`), written owner-only. There is no moderation yet
//! beyond the host or nobody being able to delete a post.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::sync::RwLock;

const MAX_TITLE_CHARS: usize = 80;
const MAX_DETAIL_CHARS: usize = 500;
const MAX_PLACE_CHARS: usize = 100;
/// Posts one rider may have upcoming at once.
const MAX_PER_HOST: usize = 10;
/// A meetup stays listed this long after it starts.
const LINGER_SECONDS: i64 = 3 * 3_600;
/// Meetups can be posted up to a year ahead.
const MAX_AHEAD_SECONDS: i64 = 366 * 86_400;
pub const MAX_RADIUS_KM: f64 = 500.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meetup {
    pub id: String,
    pub title: String,
    pub details: String,
    /// Name of the meeting place, e.g. "Alice's Restaurant, Woodside".
    pub place: String,
    pub latitude: f64,
    pub longitude: f64,
    pub starts_unix: i64,
    pub host_name: String,
    pub host_email: String,
    #[serde(default)]
    pub going: Vec<String>,
    pub created_unix: i64,
    /// `ride`, `event` or `meetup`.
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Short labels from `TAGS`, e.g. "Beginner friendly".
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub links: Vec<SocialLink>,
}

fn default_kind() -> String {
    "ride".to_owned()
}

/// A link to the event or group on another platform.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SocialLink {
    /// One of the names in `PLATFORMS`, decided by the server from the address.
    pub platform: String,
    pub url: String,
}

pub const KINDS: [&str; 3] = ["ride", "event", "meetup"];
pub const TAGS: [&str; 10] =
    ["Chill pace", "Spirited", "Twisties", "Coffee stop", "Beginner friendly", "Bike night", "Track day", "Charity", "Overnight", "Off-road"];
/// Platform name and the hosts that belong to it.
const PLATFORMS: [(&str, &[&str]); 8] = [
    ("Facebook", &["facebook.com", "www.facebook.com", "m.facebook.com", "fb.me", "fb.com"]),
    ("Instagram", &["instagram.com", "www.instagram.com"]),
    ("Meetup", &["meetup.com", "www.meetup.com"]),
    ("Eventbrite", &["eventbrite.com", "www.eventbrite.com"]),
    ("Strava", &["strava.com", "www.strava.com"]),
    ("Discord", &["discord.gg", "discord.com"]),
    ("WhatsApp", &["chat.whatsapp.com"]),
    ("YouTube", &["youtube.com", "www.youtube.com", "youtu.be"]),
];
const MAX_LINKS: usize = 3;

/// A link the board will show, or why not. Must be a plain https address on
/// one of the known platforms: no logins, ports or odd schemes.
pub fn social_link(raw: &str) -> Result<SocialLink, String> {
    let raw = raw.trim();
    if raw.len() > 300 {
        return Err("That link is too long.".to_owned());
    }
    // People paste addresses without the scheme.
    let with_scheme = if raw.contains("://") { raw.to_owned() } else { format!("https://{raw}") };
    let parsed = url::Url::parse(&with_scheme).map_err(|_| "That doesn't look like a web link.".to_owned())?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return Err("Links must be ordinary https addresses.".to_owned());
    }
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    let platform = PLATFORMS.iter().find(|(_, hosts)| hosts.contains(&host.as_str())).map(|(name, _)| *name);
    match platform {
        Some(platform) => Ok(SocialLink { platform: platform.to_owned(), url: parsed.to_string() }),
        None => Err("Links can go to Facebook, Instagram, Meetup, Eventbrite, Strava, Discord, WhatsApp or YouTube.".to_owned()),
    }
}

fn social_links(raw: &[String]) -> Result<Vec<SocialLink>, String> {
    let wanted: Vec<&String> = raw.iter().filter(|link| !link.trim().is_empty()).collect();
    if wanted.len() > MAX_LINKS {
        return Err(format!("At most {MAX_LINKS} links."));
    }
    let mut links: Vec<SocialLink> = Vec::new();
    for link in wanted {
        let link = social_link(link)?;
        if !links.contains(&link) {
            links.push(link);
        }
    }
    Ok(links)
}

/// A club, group or page riders can follow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Club {
    pub id: String,
    pub name: String,
    /// Where it rides, in the lister's words: "East Bay", "Santa Cruz mountains".
    pub area: String,
    pub about: String,
    pub latitude: f64,
    pub longitude: f64,
    pub links: Vec<SocialLink>,
    pub added_by: String,
    #[serde(default)]
    pub followers: Vec<String>,
    pub created_unix: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewClub {
    pub name: String,
    #[serde(default)]
    pub area: String,
    #[serde(default)]
    pub about: String,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default)]
    pub links: Vec<String>,
}

const MAX_CLUBS_PER_RIDER: usize = 10;

/// What a rider submits to post a meetup.
#[derive(Debug, Clone, Deserialize)]
pub struct NewMeetup {
    pub title: String,
    #[serde(default)]
    pub details: String,
    pub place: String,
    pub latitude: f64,
    pub longitude: f64,
    pub starts_unix: i64,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Addresses as typed; checked and labelled by `social_link`.
    #[serde(default)]
    pub links: Vec<String>,
}

fn clean(text: &str, max_chars: usize) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n').take(max_chars).collect::<String>().trim().to_owned()
}

fn first_name(name: &str) -> String {
    let first = name.split_whitespace().next().unwrap_or("");
    if first.is_empty() { "A rider".to_owned() } else { first.chars().take(30).collect() }
}

pub struct MeetupBoard {
    path: Option<PathBuf>,
    meetups: RwLock<Vec<Meetup>>,
    clubs: RwLock<Vec<Club>>,
}

fn clubs_path(path: &std::path::Path) -> PathBuf {
    path.with_extension("clubs.json")
}

impl MeetupBoard {
    pub async fn load(path: PathBuf) -> Self {
        let meetups = crate::secure_store::load_json_or_exit(&path, "the community file");
        let clubs = crate::secure_store::load_json_or_exit(&clubs_path(&path), "the clubs file");
        Self { path: Some(path), meetups: RwLock::new(meetups), clubs: RwLock::new(clubs) }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self { path: None, meetups: RwLock::new(Vec::new()), clubs: RwLock::new(Vec::new()) }
    }

    /// What one rider sees of a meetup: no account emails, only a count and
    /// whether they themselves are going or hosting.
    fn view(meetup: &Meetup, viewer: &str, distance_km: Option<f64>) -> Value {
        json!({
            "id": meetup.id, "title": meetup.title, "details": meetup.details, "place": meetup.place,
            "latitude": meetup.latitude, "longitude": meetup.longitude, "starts_unix": meetup.starts_unix,
            "host": first_name(&meetup.host_name), "mine": meetup.host_email == viewer,
            "going": meetup.going.len() + 1, "im_going": meetup.host_email == viewer || meetup.going.iter().any(|email| email == viewer),
            "distance_km": distance_km.map(|d| (d * 10.0).round() / 10.0),
            "kind": meetup.kind, "tags": meetup.tags, "links": meetup.links, "posted_unix": meetup.created_unix,
        })
    }

    /// A club is stored near where its lister was standing, which may be
    /// their home. So no position and no distance is ever sent back: with
    /// distances from a few places, anyone could work out that spot.
    fn club_view(club: &Club, viewer: &str) -> Value {
        json!({
            "id": club.id, "name": club.name, "area": club.area, "about": club.about, "links": club.links,
            "followers": club.followers.len(), "following": club.followers.iter().any(|email| email == viewer),
            "mine": club.added_by == viewer,
        })
    }

    /// Clubs and pages within range, most followed first.
    pub async fn clubs_nearby(&self, viewer: &str, latitude: f64, longitude: f64, radius_km: f64) -> Vec<Value> {
        let viewer = viewer.to_lowercase();
        let radius_km = radius_km.clamp(1.0, MAX_RADIUS_KM);
        let clubs = self.clubs.read().await;
        let mut found: Vec<(&Club, f64)> = clubs
            .iter()
            .map(|club| (club, crate::road_conditions::distance_km(latitude, longitude, club.latitude, club.longitude)))
            .filter(|(club, distance)| *distance <= radius_km || club.added_by == viewer)
            .collect();
        found.sort_by(|a, b| b.0.followers.len().cmp(&a.0.followers.len()).then(a.1.total_cmp(&b.1)));
        found.into_iter().take(60).map(|(club, _)| Self::club_view(club, &viewer)).collect()
    }

    pub async fn add_club(&self, email: &str, new: NewClub, now: i64) -> Result<Value, String> {
        let email = email.to_lowercase();
        let name = clean(&new.name, MAX_TITLE_CHARS);
        if name.len() < 3 {
            return Err("Give the club or page a name.".to_owned());
        }
        if !new.latitude.is_finite() || !new.longitude.is_finite() || new.latitude.abs() > 90.0 || new.longitude.abs() > 180.0 {
            return Err("Your location is needed to place the club.".to_owned());
        }
        let links = social_links(&new.links)?;
        if links.is_empty() {
            return Err("Add the club's Facebook, Instagram or other page link.".to_owned());
        }
        let club = {
            let mut clubs = self.clubs.write().await;
            if clubs.iter().filter(|club| club.added_by == email).count() >= MAX_CLUBS_PER_RIDER {
                return Err(format!("You've listed {MAX_CLUBS_PER_RIDER} clubs already. Remove one first."));
            }
            if clubs.iter().any(|club| club.links.iter().any(|link| links.contains(link))) {
                return Err("That page is already listed.".to_owned());
            }
            let club = Club {
                id: format!("c{:x}{:08x}", now, rand::random::<u32>()),
                name,
                area: clean(&new.area, MAX_PLACE_CHARS),
                about: clean(&new.about, 240),
                // Placed only to the nearest tenth of a degree (roughly 10 km),
                // enough to decide which riders are "nearby".
                latitude: (new.latitude * 10.0).round() / 10.0,
                longitude: (new.longitude * 10.0).round() / 10.0,
                links,
                added_by: email.clone(),
                followers: vec![email.clone()],
                created_unix: now,
            };
            clubs.push(club.clone());
            club
        };
        self.persist_clubs().await;
        Ok(Self::club_view(&club, &email))
    }

    pub async fn follow_club(&self, email: &str, id: &str, follow: bool) -> Option<Value> {
        let email = email.to_lowercase();
        let view = {
            let mut clubs = self.clubs.write().await;
            let club = clubs.iter_mut().find(|club| club.id == id)?;
            club.followers.retain(|existing| existing != &email);
            if follow && club.followers.len() < 5_000 {
                club.followers.push(email.clone());
            }
            Self::club_view(club, &email)
        };
        self.persist_clubs().await;
        Some(view)
    }

    /// Removes a club the rider listed.
    pub async fn remove_club(&self, email: &str, id: &str) -> bool {
        let email = email.to_lowercase();
        let removed = {
            let mut clubs = self.clubs.write().await;
            let before = clubs.len();
            clubs.retain(|club| !(club.id == id && club.added_by == email));
            clubs.len() != before
        };
        if removed {
            self.persist_clubs().await;
        }
        removed
    }

    /// Clubs the rider listed, for "Download my data".
    pub async fn clubs_added_by(&self, email: &str) -> Vec<Value> {
        let email = email.to_lowercase();
        self.clubs.read().await.iter().filter(|club| club.added_by == email).map(|club| Self::club_view(club, &email)).collect()
    }

    async fn persist_clubs(&self) {
        let Some(path) = &self.path else { return };
        let Ok(snapshot) = serde_json::to_vec_pretty(&*self.clubs.read().await) else { return };
        crate::garage::write_private(&clubs_path(path), snapshot).await;
    }

    /// Upcoming meetups within range, soonest first.
    pub async fn nearby(&self, viewer: &str, latitude: f64, longitude: f64, radius_km: f64, now: i64) -> Vec<Value> {
        let viewer = viewer.to_lowercase();
        let radius_km = radius_km.clamp(1.0, MAX_RADIUS_KM);
        let meetups = self.meetups.read().await;
        let mut found: Vec<(&Meetup, f64)> = meetups
            .iter()
            .filter(|meetup| meetup.starts_unix + LINGER_SECONDS > now)
            .map(|meetup| (meetup, crate::road_conditions::distance_km(latitude, longitude, meetup.latitude, meetup.longitude)))
            // A rider always sees their own posts, wherever they are.
            .filter(|(meetup, distance)| *distance <= radius_km || meetup.host_email == viewer)
            .collect();
        found.sort_by_key(|(meetup, _)| meetup.starts_unix);
        found.into_iter().take(100).map(|(meetup, distance)| Self::view(meetup, &viewer, Some(distance))).collect()
    }

    pub async fn create(&self, host_email: &str, host_name: &str, new: NewMeetup, now: i64) -> Result<Value, String> {
        let host_email = host_email.to_lowercase();
        let title = clean(&new.title, MAX_TITLE_CHARS);
        let place = clean(&new.place, MAX_PLACE_CHARS);
        if title.len() < 3 {
            return Err("Give the ride a title.".to_owned());
        }
        if place.is_empty() {
            return Err("Name the meeting place.".to_owned());
        }
        if !new.latitude.is_finite() || !new.longitude.is_finite() || new.latitude.abs() > 90.0 || new.longitude.abs() > 180.0 {
            return Err("Pick the meeting place on the map.".to_owned());
        }
        if new.starts_unix <= now {
            return Err("Pick a time in the future.".to_owned());
        }
        if new.starts_unix > now + MAX_AHEAD_SECONDS {
            return Err("Pick a time within the next year.".to_owned());
        }
        if !KINDS.contains(&new.kind.as_str()) {
            return Err("Choose ride, event or meetup.".to_owned());
        }
        // Only known tags, each once, at most four.
        let mut tags: Vec<String> = Vec::new();
        for tag in &new.tags {
            if let Some(known) = TAGS.iter().find(|known| known.eq_ignore_ascii_case(tag.trim())) {
                if !tags.iter().any(|existing| existing == known) && tags.len() < 4 {
                    tags.push((*known).to_owned());
                }
            }
        }
        let links = social_links(&new.links)?;
        let meetup = {
            let mut meetups = self.meetups.write().await;
            meetups.retain(|meetup| meetup.starts_unix + LINGER_SECONDS > now);
            if meetups.iter().filter(|meetup| meetup.host_email == host_email).count() >= MAX_PER_HOST {
                return Err(format!("You already have {MAX_PER_HOST} upcoming posts. Delete one first."));
            }
            let meetup = Meetup {
                id: format!("m{:x}{:08x}", now, rand::random::<u32>()),
                title,
                details: clean(&new.details, MAX_DETAIL_CHARS),
                place,
                // Six decimals is about 10 cm: plenty for a meeting place.
                latitude: (new.latitude * 1e6).round() / 1e6,
                longitude: (new.longitude * 1e6).round() / 1e6,
                starts_unix: new.starts_unix,
                host_name: host_name.to_owned(),
                host_email: host_email.clone(),
                going: Vec::new(),
                created_unix: now,
                kind: new.kind.clone(),
                tags,
                links,
            };
            meetups.push(meetup.clone());
            meetup
        };
        self.persist().await;
        Ok(Self::view(&meetup, &host_email, None))
    }

    /// The rider's own posts, for "Download my data". Other riders' accounts
    /// are left out; only how many are going is included.
    pub async fn posted_by(&self, email: &str) -> Vec<Value> {
        let email = email.to_lowercase();
        self.meetups.read().await.iter().filter(|meetup| meetup.host_email == email).map(|meetup| Self::view(meetup, &email, None)).collect()
    }

    /// Marks the rider as going or not. `None` when there is no such meetup.
    pub async fn set_going(&self, email: &str, id: &str, going: bool) -> Option<Value> {
        let email = email.to_lowercase();
        let view = {
            let mut meetups = self.meetups.write().await;
            let meetup = meetups.iter_mut().find(|meetup| meetup.id == id)?;
            meetup.going.retain(|existing| existing != &email);
            if going && meetup.host_email != email && meetup.going.len() < 500 {
                meetup.going.push(email.clone());
            }
            Self::view(meetup, &email, None)
        };
        self.persist().await;
        Some(view)
    }

    /// Deletes the rider's own post.
    pub async fn delete(&self, email: &str, id: &str) -> bool {
        let email = email.to_lowercase();
        let removed = {
            let mut meetups = self.meetups.write().await;
            let before = meetups.len();
            meetups.retain(|meetup| !(meetup.id == id && meetup.host_email == email));
            meetups.len() != before
        };
        if removed {
            self.persist().await;
        }
        removed
    }

    async fn persist(&self) {
        let Some(path) = &self.path else { return };
        let Ok(snapshot) = serde_json::to_vec_pretty(&*self.meetups.read().await) else { return };
        crate::garage::write_private(path, snapshot).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000;

    fn new(title: &str, starts: i64) -> NewMeetup {
        NewMeetup { title: title.to_owned(), details: "Coffee, then the coast road.".to_owned(), place: "Example Cafe".to_owned(), latitude: 37.80, longitude: -122.27, starts_unix: starts, kind: "ride".to_owned(), tags: Vec::new(), links: Vec::new() }
    }

    #[tokio::test]
    async fn riders_nearby_see_a_post_without_any_account_details() {
        let board = MeetupBoard::in_memory();
        let posted = board.create("Host@example.com", "Sam Rivera", new("Sunday coast ride", NOW + 86_400), NOW).await.unwrap();
        assert_eq!((posted["host"].as_str(), posted["mine"].as_bool(), posted["going"].as_u64()), (Some("Sam"), Some(true), Some(1)));
        let seen = board.nearby("other@example.com", 37.77, -122.42, 50.0, NOW).await;
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0]["mine"].as_bool(), seen[0]["im_going"].as_bool()), (Some(false), Some(false)));
        let text = serde_json::to_string(&seen).unwrap();
        assert!(!text.contains("example.com") && !text.contains("Rivera"), "no emails or surnames: {text}");
        assert!(board.nearby("other@example.com", 34.05, -118.24, 50.0, NOW).await.is_empty(), "Los Angeles is out of range");
        assert_eq!(board.nearby("host@example.com", 34.05, -118.24, 50.0, NOW).await.len(), 1, "the host always sees their own post");
    }

    #[tokio::test]
    async fn going_is_counted_once_and_can_be_undone() {
        let board = MeetupBoard::in_memory();
        let id = board.create("host@example.com", "Sam", new("Sunday coast ride", NOW + 86_400), NOW).await.unwrap()["id"].as_str().unwrap().to_owned();
        board.set_going("a@example.com", &id, true).await.unwrap();
        let again = board.set_going("A@example.com", &id, true).await.unwrap();
        assert_eq!((again["going"].as_u64(), again["im_going"].as_bool()), (Some(2), Some(true)));
        assert_eq!(board.set_going("host@example.com", &id, true).await.unwrap()["going"], 2, "the host is already counted");
        assert_eq!(board.set_going("a@example.com", &id, false).await.unwrap()["going"], 1);
        assert!(board.set_going("a@example.com", "nope", true).await.is_none());
    }

    #[tokio::test]
    async fn only_the_host_can_delete_and_old_meetups_drop_off() {
        let board = MeetupBoard::in_memory();
        let id = board.create("host@example.com", "Sam", new("Sunday coast ride", NOW + 3_600), NOW).await.unwrap()["id"].as_str().unwrap().to_owned();
        assert!(!board.delete("other@example.com", &id).await);
        assert_eq!(board.nearby("x@example.com", 37.8, -122.27, 10.0, NOW + 3_600 + LINGER_SECONDS + 1).await.len(), 0, "gone a few hours after it started");
        assert_eq!(board.nearby("x@example.com", 37.8, -122.27, 10.0, NOW + 3_700).await.len(), 1, "still listed just after the start");
        assert!(board.delete("host@example.com", &id).await);
    }

    #[tokio::test]
    async fn a_riders_export_holds_only_their_own_posts() {
        let board = MeetupBoard::in_memory();
        let id = board.create("host@example.com", "Sam", new("Sunday coast ride", NOW + 86_400), NOW).await.unwrap()["id"].as_str().unwrap().to_owned();
        board.create("other@example.com", "Ana", new("Evening loop", NOW + 86_400), NOW).await.unwrap();
        board.set_going("friend@example.com", &id, true).await.unwrap();
        let mine = board.posted_by("Host@example.com").await;
        assert_eq!(mine.len(), 1);
        let text = serde_json::to_string(&mine).unwrap();
        assert!(text.contains("Sunday coast ride") && !text.contains("Evening loop") && !text.contains("example.com"), "{text}");
    }

    #[test]
    fn social_links_are_https_on_known_platforms_and_labelled_by_the_server() {
        let facebook = social_link("  https://www.facebook.com/events/1234567890/ ").unwrap();
        assert_eq!((facebook.platform.as_str(), facebook.url.as_str()), ("Facebook", "https://www.facebook.com/events/1234567890/"));
        assert_eq!(social_link("instagram.com/example_riders").unwrap().platform, "Instagram", "a pasted address without https:// is accepted");
        assert_eq!(social_link("https://fb.me/e/abc").unwrap().platform, "Facebook");
        for bad in [
            "http://www.facebook.com/events/1",                 // not https
            "https://facebook.com.attacker.example/events/1",   // look-alike host
            "https://attacker.example/?u=facebook.com",
            "https://user:pass@www.facebook.com/x",
            "https://www.facebook.com:8443/x",
            "javascript:alert(1)",
            "data:text/html,hi",
            "",
        ] {
            assert!(social_link(bad).is_err(), "{bad:?} must be refused");
        }
        assert!(social_links(&["a".repeat(400)]).is_err());
        assert!(social_links(&vec!["instagram.com/a".to_owned(); 4]).is_err(), "too many");
        assert_eq!(social_links(&["instagram.com/a".to_owned(), " ".to_owned(), "https://instagram.com/a".to_owned()]).unwrap().len(), 1, "blanks and repeats are dropped");
    }

    #[tokio::test]
    async fn a_post_carries_its_kind_tags_and_social_links() {
        let board = MeetupBoard::in_memory();
        let mut post = new("Bike night at the diner", NOW + 86_400);
        post.kind = "event".to_owned();
        post.tags = vec!["bike night".to_owned(), "Made-up tag".to_owned(), "Coffee stop".to_owned(), "Bike night".to_owned()];
        post.links = vec!["https://www.facebook.com/events/42".to_owned(), "instagram.com/example_riders".to_owned()];
        let posted = board.create("host@example.com", "Sam", post, NOW).await.unwrap();
        assert_eq!(posted["kind"], "event");
        assert_eq!(posted["tags"], json!(["Bike night", "Coffee stop"]), "only known tags, once each");
        assert_eq!(posted["links"][0]["platform"], "Facebook");
        assert_eq!(posted["links"][1]["url"], "https://instagram.com/example_riders");
        let mut bad_link = new("Shady ride", NOW + 86_400);
        bad_link.links = vec!["https://attacker.example/phish".to_owned()];
        assert!(board.create("host@example.com", "Sam", bad_link, NOW).await.is_err());
        let mut bad_kind = new("Odd kind", NOW + 86_400);
        bad_kind.kind = "rally<script>".to_owned();
        assert!(board.create("host@example.com", "Sam", bad_kind, NOW).await.is_err());
    }

    #[tokio::test]
    async fn clubs_can_be_listed_followed_and_removed_by_their_lister() {
        let board = MeetupBoard::in_memory();
        let club = |name: &str, link: &str| NewClub { name: name.to_owned(), area: "East Bay".to_owned(), about: "Sunday rides".to_owned(), latitude: 37.8044, longitude: -122.2712, links: vec![link.to_owned()] };
        let listed = board.add_club("Lister@example.com", club("Example Riders", "https://www.facebook.com/groups/example"), NOW).await.unwrap();
        let id = listed["id"].as_str().unwrap().to_owned();
        assert_eq!((listed["followers"].as_u64(), listed["following"].as_bool(), listed["mine"].as_bool()), (Some(1), Some(true), Some(true)));
        assert!(board.add_club("x@example.com", club("Copy", "https://www.facebook.com/groups/example"), NOW).await.is_err(), "the same page isn't listed twice");
        assert!(board.add_club("x@example.com", club("No link", " "), NOW).await.is_err());
        assert!(board.add_club("x@example.com", club("Bad link", "https://attacker.example"), NOW).await.is_err());
        assert_eq!(board.follow_club("fan@example.com", &id, true).await.unwrap()["followers"], 2);
        assert_eq!(board.follow_club("fan@example.com", &id, true).await.unwrap()["followers"], 2, "following twice counts once");
        let seen = board.clubs_nearby("other@example.com", 37.77, -122.42, 50.0).await;
        assert_eq!(seen.len(), 1);
        for hidden in ["latitude", "longitude", "distance_km", "added_by"] {
            assert!(seen[0].get(hidden).is_none(), "'{hidden}' would help locate the rider who listed the club");
        }
        let stored = board.clubs.read().await[0].clone();
        assert_eq!((stored.latitude, stored.longitude), (37.8, -122.3), "kept only to a tenth of a degree");
        let text = serde_json::to_string(&seen).unwrap();
        assert!(!text.contains("example.com\"") && !text.contains("@"), "no account emails: {text}");
        assert!(board.clubs_nearby("other@example.com", 34.05, -118.24, 50.0).await.is_empty());
        assert_eq!(board.follow_club("fan@example.com", &id, false).await.unwrap()["followers"], 1);
        assert!(!board.remove_club("fan@example.com", &id).await, "only the lister can remove it");
        assert_eq!(board.clubs_added_by("lister@example.com").await.len(), 1);
        assert!(board.remove_club("lister@example.com", &id).await);
    }

    #[tokio::test]
    async fn bad_posts_are_refused() {
        let board = MeetupBoard::in_memory();
        assert!(board.create("h@example.com", "Sam", new("Hi", NOW + 100), NOW).await.is_err(), "title too short");
        assert!(board.create("h@example.com", "Sam", new("Past ride", NOW - 100), NOW).await.is_err());
        assert!(board.create("h@example.com", "Sam", new("Far future", NOW + 2 * MAX_AHEAD_SECONDS), NOW).await.is_err());
        let mut nowhere = new("Nowhere ride", NOW + 100);
        nowhere.latitude = f64::NAN;
        assert!(board.create("h@example.com", "Sam", nowhere, NOW).await.is_err());
        let mut unnamed = new("Unnamed place", NOW + 100);
        unnamed.place = "  ".to_owned();
        assert!(board.create("h@example.com", "Sam", unnamed, NOW).await.is_err());
        for n in 0..MAX_PER_HOST {
            board.create("h@example.com", "Sam", new(&format!("Ride {n}"), NOW + 100), NOW).await.unwrap();
        }
        assert!(board.create("h@example.com", "Sam", new("One too many", NOW + 100), NOW).await.is_err());
        assert_eq!(first_name(""), "A rider");
    }
}
