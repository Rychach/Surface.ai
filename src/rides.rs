//! Each rider's ride history: one summary per recorded ride.
//!
//! The Ride page records a ride on the device and, when it ends, saves a
//! summary here: when, how long, how far, how fast, which bike. The GPS
//! track itself never leaves the device, so the server holds no record of
//! where the rider lives or goes.
//!
//! Stored per account in one JSON file (`HUD_RIDES_PATH`, default
//! `data/rides.json`), written owner-only.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::RwLock;

/// Rides kept per rider; the oldest go first when full.
const MAX_RIDES: usize = 500;
/// 400 km/h in metres per second: anything faster is a GPS glitch.
const MAX_SPEED_MPS: f64 = 111.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Ride {
    pub id: String,
    pub started_unix: i64,
    pub duration_s: u32,
    pub distance_m: f64,
    #[serde(default)]
    pub max_speed_mps: f64,
    /// The bike's name at the time, e.g. "2025 Yamaha MT-10 SP".
    #[serde(default)]
    pub bike: String,
}

impl Ride {
    fn validated(mut self) -> Result<Self, String> {
        if self.id.is_empty() || self.id.len() > 40 || !self.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("ride id is invalid".to_owned());
        }
        if self.started_unix < 1_500_000_000 || self.started_unix > 4_102_444_800 {
            return Err("ride start time is out of range".to_owned());
        }
        if self.duration_s == 0 || self.duration_s > 48 * 3_600 {
            return Err("ride duration is out of range".to_owned());
        }
        if !self.distance_m.is_finite() || self.distance_m < 0.0 || self.distance_m > 5_000_000.0 {
            return Err("ride distance is out of range".to_owned());
        }
        if !self.max_speed_mps.is_finite() || self.max_speed_mps < 0.0 {
            return Err("ride speed is invalid".to_owned());
        }
        self.max_speed_mps = self.max_speed_mps.min(MAX_SPEED_MPS);
        self.bike = self.bike.chars().filter(|c| !c.is_control()).take(80).collect::<String>().trim().to_owned();
        Ok(self)
    }
}

pub struct RideStore {
    path: Option<PathBuf>,
    riders: RwLock<HashMap<String, Vec<Ride>>>,
}

impl RideStore {
    pub async fn load(path: PathBuf) -> Self {
        let riders = match tokio::fs::read(&path).await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("Rides file {} could not be read ({error}); starting empty.", path.display());
                HashMap::new()
            }),
            Err(_) => HashMap::new(),
        };
        Self { path: Some(path), riders: RwLock::new(riders) }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self { path: None, riders: RwLock::new(HashMap::new()) }
    }

    /// The rider's rides, newest first.
    pub async fn list(&self, email: &str) -> Vec<Ride> {
        let mut rides = self.riders.read().await.get(&email.to_lowercase()).cloned().unwrap_or_default();
        rides.sort_by(|a, b| b.started_unix.cmp(&a.started_unix));
        rides
    }

    /// Saves a ride; saving the same id again replaces it.
    pub async fn save(&self, email: &str, ride: Ride) -> Result<(), String> {
        let ride = ride.validated()?;
        {
            let mut riders = self.riders.write().await;
            let rides = riders.entry(email.to_lowercase()).or_default();
            rides.retain(|existing| existing.id != ride.id);
            rides.push(ride);
            if rides.len() > MAX_RIDES {
                rides.sort_by(|a, b| a.started_unix.cmp(&b.started_unix));
                let extra = rides.len() - MAX_RIDES;
                rides.drain(..extra);
            }
        }
        self.persist().await;
        Ok(())
    }

    pub async fn delete(&self, email: &str, id: &str) -> bool {
        let removed = {
            let mut riders = self.riders.write().await;
            let Some(rides) = riders.get_mut(&email.to_lowercase()) else { return false };
            let before = rides.len();
            rides.retain(|ride| ride.id != id);
            rides.len() != before
        };
        if removed {
            self.persist().await;
        }
        removed
    }

    async fn persist(&self) {
        let Some(path) = &self.path else { return };
        let Ok(snapshot) = serde_json::to_vec_pretty(&*self.riders.read().await) else { return };
        crate::garage::write_private(path, &snapshot).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ride(id: &str, started: i64) -> Ride {
        Ride { id: id.to_owned(), started_unix: started, duration_s: 1_800, distance_m: 24_000.0, max_speed_mps: 29.0, bike: "2025 Yamaha MT-10 SP".to_owned() }
    }

    #[tokio::test]
    async fn rides_are_per_rider_newest_first_and_replaceable() {
        let store = RideStore::in_memory();
        store.save("A@example.com", ride("r1", 1_790_000_000)).await.unwrap();
        store.save("a@example.com", ride("r2", 1_795_000_000)).await.unwrap();
        let mut longer = ride("r1", 1_790_000_000);
        longer.distance_m = 30_000.0;
        store.save("a@example.com", longer).await.unwrap();
        let rides = store.list("a@example.com").await;
        assert_eq!(rides.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["r2", "r1"]);
        assert_eq!(rides[1].distance_m, 30_000.0, "saving the same id again replaces it");
        assert!(store.list("b@example.com").await.is_empty());
        assert!(!store.delete("b@example.com", "r1").await, "one rider can't delete another's ride");
        assert!(store.delete("a@example.com", "r1").await);
        assert_eq!(store.list("a@example.com").await.len(), 1);
    }

    #[tokio::test]
    async fn nonsense_rides_are_refused_and_gps_glitches_are_capped() {
        let store = RideStore::in_memory();
        let mut bad = ride("r1", 1_790_000_000);
        bad.duration_s = 0;
        assert!(store.save("a@example.com", bad).await.is_err());
        let mut bad = ride("r 1", 1_790_000_000);
        bad.id = "has space".to_owned();
        assert!(store.save("a@example.com", bad).await.is_err());
        let mut bad = ride("r1", 12);
        bad.distance_m = f64::NAN;
        assert!(store.save("a@example.com", bad).await.is_err());
        let mut glitch = ride("r3", 1_790_000_000);
        glitch.max_speed_mps = 900.0;
        store.save("a@example.com", glitch).await.unwrap();
        assert_eq!(store.list("a@example.com").await[0].max_speed_mps, MAX_SPEED_MPS);
    }
}
