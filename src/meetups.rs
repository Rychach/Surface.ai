//! The community board: group rides and meetups that riders post on Surface
//! for other riders nearby.
//!
//! A rider posts a title, a time, a public meeting place (picked on the map)
//! and a few details; riders within range see it and can say they're going.
//! Only the host's first name is shown. Who is going is kept as a count: the
//! list of accounts never leaves the server.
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
}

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
}

impl MeetupBoard {
    pub async fn load(path: PathBuf) -> Self {
        let meetups = crate::secure_store::load_json_or_exit(&path, "the community file");
        Self { path: Some(path), meetups: RwLock::new(meetups) }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self { path: None, meetups: RwLock::new(Vec::new()) }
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
        })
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
        NewMeetup { title: title.to_owned(), details: "Coffee, then the coast road.".to_owned(), place: "Example Cafe".to_owned(), latitude: 37.80, longitude: -122.27, starts_unix: starts }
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
