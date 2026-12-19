//! Each rider's paddock: their motorcycles, each with a maintenance and
//! repair log pinned to parts of the bike, and their riding gear.
//!
//! The Garage page (`/marie/garage`) shows a 3D motorcycle; every record
//! belongs to one part of it (front brake, chain, engine...). A record is
//! either maintenance that was done, optionally with when it is next due, or
//! a repair that is needed until the rider marks it fixed.
//!
//! A rider can keep several motorcycles (the paddock); one is active, and
//! each has its own log. Gear (helmets, jackets, airbag vests, pants, boots,
//! gloves) is kept alongside, filtered by category on the page.
//!
//! The page saves the whole paddock at once; this module validates it and
//! keeps it per account in one JSON file (`HUD_GARAGE_PATH`, default
//! `data/garage.json`), written owner-only. Marie reads a short summary
//! through `get_garage`, so "what's due on my bike?" has a real answer.
//!
//! No service intervals are built in: when something is next due is whatever
//! the rider entered, never a figure invented here.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

/// The parts of the bike a record can be pinned to (the same ids the Garage page uses).
pub const PARTS: [&str; 15] = [
    "front_tire", "rear_tire", "front_brake", "rear_brake", "fork", "shock", "chain", "engine", "radiator",
    "exhaust", "electrics", "tank", "controls", "lights", "body",
];
const MAX_RECORDS: usize = 300;
const MAX_TITLE_CHARS: usize = 80;
const MAX_NOTE_CHARS: usize = 500;
const MAX_ODOMETER: u32 = 2_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Service that was carried out.
    Maintenance,
    /// Something wrong that needs fixing.
    Repair,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub part: String,
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    pub note: String,
    /// Maintenance is always done; a repair is done once fixed.
    #[serde(default)]
    pub done: bool,
    /// `YYYY-MM-DD`: when the work was done, or when the problem was noticed.
    pub date: String,
    #[serde(default)]
    pub odometer: Option<u32>,
    /// Maintenance only: when the rider wants to do it again.
    #[serde(default)]
    pub due_odometer: Option<u32>,
    #[serde(default)]
    pub due_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BikeLog {
    /// The bike's current odometer reading, in `unit`.
    #[serde(default)]
    pub odometer: Option<u32>,
    /// `mi` or `km`.
    #[serde(default = "default_unit")]
    pub unit: String,
    #[serde(default)]
    pub records: Vec<Record>,
    #[serde(default)]
    pub updated_at_unix: i64,
}

impl Default for BikeLog {
    fn default() -> Self {
        Self { odometer: None, unit: default_unit(), records: Vec::new(), updated_at_unix: 0 }
    }
}

fn default_unit() -> String {
    "mi".to_owned()
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| if index == 4 || index == 7 { *byte == b'-' } else { byte.is_ascii_digit() })
}

fn clean(text: &str, max_chars: usize) -> String {
    text.chars().filter(|character| !character.is_control()).take(max_chars).collect::<String>().trim().to_owned()
}

/// Like `clean`, for notes: line breaks are kept, since a note is typed in a
/// multi-line box and shown that way.
fn clean_note(text: &str) -> String {
    text.replace("\r\n", "\n").chars().filter(|character| !character.is_control() || *character == '\n').take(MAX_NOTE_CHARS).collect::<String>().trim().to_owned()
}

/// Today's date as `YYYY-MM-DD` (UTC), from the system clock.
pub fn today() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0);
    date_from_days(seconds.div_euclid(86_400))
}

/// Civil date for a count of days since 1970-01-01.
fn date_from_days(days: i64) -> String {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

impl BikeLog {
    /// Checks a log sent by the page and returns a cleaned copy, or why it
    /// was refused.
    pub fn validated(mut self) -> Result<Self, String> {
        // A log that never had its unit chosen arrives with an empty one.
        // That is miles (the default), not a reason to refuse the save.
        if self.unit.trim().is_empty() {
            self.unit = "mi".to_owned();
        }
        if self.unit != "mi" && self.unit != "km" {
            return Err("unit must be mi or km".to_owned());
        }
        if self.records.len() > MAX_RECORDS {
            return Err(format!("at most {MAX_RECORDS} records"));
        }
        if self.odometer.is_some_and(|value| value > MAX_ODOMETER) {
            return Err("odometer is out of range".to_owned());
        }
        let mut seen = std::collections::HashSet::new();
        for record in &mut self.records {
            if record.id.is_empty() || record.id.len() > 40 || !record.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err("record id is invalid".to_owned());
            }
            if !seen.insert(record.id.clone()) {
                return Err("record ids must be unique".to_owned());
            }
            if !PARTS.contains(&record.part.as_str()) {
                return Err(format!("unknown part '{}'", clean(&record.part, 30)));
            }
            record.title = clean(&record.title, MAX_TITLE_CHARS);
            record.note = clean_note(&record.note);
            if record.title.is_empty() {
                return Err("every record needs a title".to_owned());
            }
            if !is_date(&record.date) || record.due_date.as_deref().is_some_and(|date| !is_date(date)) {
                return Err("dates must be YYYY-MM-DD".to_owned());
            }
            if [record.odometer, record.due_odometer].iter().flatten().any(|value| *value > MAX_ODOMETER) {
                return Err("odometer is out of range".to_owned());
            }
            if record.kind == Kind::Maintenance {
                record.done = true;
            } else {
                record.due_odometer = None;
                record.due_date = None;
            }
        }
        Ok(self)
    }

    /// Repairs that still need doing.
    fn open_repairs(&self) -> Vec<&Record> {
        self.records.iter().filter(|record| record.kind == Kind::Repair && !record.done).collect()
    }

    /// Maintenance whose "next due" has arrived. Only the most recent record
    /// for the same job on the same part counts, so logging the job again
    /// clears the reminder.
    fn due(&self, today: &str) -> Vec<&Record> {
        let mut latest: HashMap<(String, String), &Record> = HashMap::new();
        for record in self.records.iter().filter(|record| record.kind == Kind::Maintenance) {
            let key = (record.part.clone(), record.title.to_lowercase());
            let newer = latest.get(&key).is_none_or(|current| {
                (record.date.as_str(), record.odometer) >= (current.date.as_str(), current.odometer)
            });
            if newer {
                latest.insert(key, record);
            }
        }
        let mut due: Vec<&Record> = latest
            .into_values()
            .filter(|record| {
                let by_distance = matches!((record.due_odometer, self.odometer), (Some(due), Some(now)) if now >= due);
                let by_date = record.due_date.as_deref().is_some_and(|date| date <= today);
                by_distance || by_date
            })
            .collect();
        due.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        due
    }

    /// What Marie is told: open repairs, what is due, and the latest work.
    pub fn summary(&self, today: &str) -> Value {
        let brief = |record: &Record| {
            without_blanks(json!({
                "part": record.part.replace('_', " "),
                "what": record.title,
                "note": short_note(&record.note),
                "date": record.date,
                "odometer": record.odometer,
                "due_odometer": record.due_odometer,
                "due_date": record.due_date,
            }))
        };
        let mut recent: Vec<&Record> = self.records.iter().filter(|record| record.done).collect();
        recent.sort_by(|a, b| b.date.cmp(&a.date));
        let (repairs, due) = (self.open_repairs(), self.due(today));
        let mut summary = json!({
            "odometer": self.odometer,
            "unit": if self.unit == "km" { "kilometres" } else { "miles" },
            "repairs_needed": repairs.iter().take(SUMMARY_LIST_MAX).map(|record| brief(record)).collect::<Vec<_>>(),
            "maintenance_due": due.iter().take(SUMMARY_LIST_MAX).map(|record| brief(record)).collect::<Vec<_>>(),
            "recent_work": recent.into_iter().take(5).map(brief).collect::<Vec<_>>(),
        });
        // Long lists are cut for speaking; the counts still say how many there are.
        if repairs.len() > SUMMARY_LIST_MAX {
            summary["repairs_needed_count"] = json!(repairs.len());
        }
        if due.len() > SUMMARY_LIST_MAX {
            summary["maintenance_due_count"] = json!(due.len());
        }
        without_blanks(summary)
    }
}

/// Most open repairs or due jobs listed per bike in Marie's summary.
const SUMMARY_LIST_MAX: usize = 10;
/// Longest record note passed to Marie; the Garage page shows the whole note.
const SUMMARY_NOTE_CHARS: usize = 200;

fn short_note(note: &str) -> String {
    if note.chars().count() <= SUMMARY_NOTE_CHARS {
        return note.to_owned();
    }
    let cut: String = note.chars().take(SUMMARY_NOTE_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// An object without its empty-text and null fields, which tell Marie nothing
/// and cost tokens on every garage question. Lists, numbers and booleans stay.
fn without_blanks(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.retain(|_, field| !field.is_null() && field.as_str() != Some(""));
    }
    value
}

/// Kinds of riding gear, in the order the page lists them.
pub const GEAR_CATEGORIES: [&str; 7] = ["helmet", "jacket", "airbag_vest", "pants", "boots", "gloves", "other"];
const MAX_BIKES: usize = 12;
const MAX_GEAR: usize = 100;
const MAX_NAME_CHARS: usize = 60;

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// One motorcycle in the paddock, with its own maintenance log.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Bike {
    pub id: String,
    /// Model year; 0 when not set yet (a log made before bikes had details).
    #[serde(default)]
    pub year: u16,
    #[serde(default)]
    pub make: String,
    #[serde(default)]
    pub model: String,
    /// Variant the catalog doesn't list, such as "SP".
    #[serde(default)]
    pub trim: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub log: BikeLog,
}

impl Bike {
    /// "MT-10 SP".
    pub fn model_with_trim(&self) -> String {
        [self.model.as_str(), self.trim.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" ")
    }

    /// "2025 Yamaha MT-10 SP".
    pub fn name(&self) -> String {
        let year = if self.year == 0 { String::new() } else { self.year.to_string() };
        let name = [year.as_str(), &self.make, &self.model, &self.trim].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" ");
        if name.is_empty() { "Motorcycle".to_owned() } else { name }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GearItem {
    pub id: String,
    /// One of `GEAR_CATEGORIES`.
    pub category: String,
    #[serde(default)]
    pub brand: String,
    pub model: String,
    #[serde(default)]
    pub size: String,
    /// `YYYY-MM-DD`, if the rider entered it.
    #[serde(default)]
    pub purchased: Option<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Paddock {
    #[serde(default)]
    pub bikes: Vec<Bike>,
    /// Id of the bike the rider is using; the first bike when unset.
    #[serde(default)]
    pub active_bike: Option<String>,
    #[serde(default)]
    pub gear: Vec<GearItem>,
    #[serde(default)]
    pub updated_at_unix: i64,
}

impl Paddock {
    /// Checks a paddock sent by the page and returns a cleaned copy, or why
    /// it was refused.
    pub fn validated(mut self) -> Result<Self, String> {
        if self.bikes.len() > MAX_BIKES {
            return Err(format!("at most {MAX_BIKES} motorcycles"));
        }
        if self.gear.len() > MAX_GEAR {
            return Err(format!("at most {MAX_GEAR} pieces of gear"));
        }
        let mut seen = std::collections::HashSet::new();
        let mut bikes = Vec::with_capacity(self.bikes.len());
        for mut bike in self.bikes {
            if !valid_id(&bike.id) || !seen.insert(bike.id.clone()) {
                return Err("motorcycle id is invalid or repeated".to_owned());
            }
            if bike.year != 0 && !(1900..=2100).contains(&bike.year) {
                return Err("model year is out of range".to_owned());
            }
            bike.make = clean(&bike.make, MAX_NAME_CHARS);
            bike.model = clean(&bike.model, MAX_NAME_CHARS);
            bike.trim = clean(&bike.trim, MAX_NAME_CHARS);
            bike.nickname = clean(&bike.nickname, MAX_NAME_CHARS);
            bike.log = bike.log.validated()?;
            bikes.push(bike);
        }
        self.bikes = bikes;
        if self.active_bike.as_ref().is_some_and(|id| !self.bikes.iter().any(|bike| &bike.id == id)) {
            self.active_bike = None;
        }
        let mut seen = std::collections::HashSet::new();
        for item in &mut self.gear {
            if !valid_id(&item.id) || !seen.insert(item.id.clone()) {
                return Err("gear id is invalid or repeated".to_owned());
            }
            if !GEAR_CATEGORIES.contains(&item.category.as_str()) {
                return Err(format!("unknown gear category '{}'", clean(&item.category, 30)));
            }
            item.brand = clean(&item.brand, MAX_NAME_CHARS);
            item.model = clean(&item.model, MAX_TITLE_CHARS);
            item.size = clean(&item.size, 20);
            item.note = clean_note(&item.note);
            if item.model.is_empty() && item.brand.is_empty() {
                return Err("gear needs a brand or a name".to_owned());
            }
            if item.purchased.as_deref().is_some_and(|date| !is_date(date)) {
                return Err("dates must be YYYY-MM-DD".to_owned());
            }
        }
        Ok(self)
    }

    /// The bike in use: the chosen one, or the first.
    pub fn active(&self) -> Option<&Bike> {
        self.active_bike.as_ref().and_then(|id| self.bikes.iter().find(|bike| &bike.id == id)).or_else(|| self.bikes.first())
    }

    fn is_empty(&self) -> bool {
        self.gear.is_empty() && self.bikes.iter().all(|bike| bike.year == 0 && bike.make.is_empty() && bike.log.odometer.is_none() && bike.log.records.is_empty())
    }

    /// What Marie is told: the bikes, the active bike's log, and the gear.
    pub fn summary(&self, today: &str) -> Value {
        let active_id = self.active().map(|bike| bike.id.as_str());
        let bikes: Vec<Value> = self
            .bikes
            .iter()
            .map(|bike| {
                let active = Some(bike.id.as_str()) == active_id;
                let mut entry = without_blanks(json!({
                    "name": bike.name(), "nickname": bike.nickname, "year": (bike.year != 0).then_some(bike.year), "make": bike.make,
                    "model": bike.model_with_trim(),
                    "active": active,
                }));
                // Every bike's log, so "what's due on the Ducati?" works too.
                if bike.log.odometer.is_some() || !bike.log.records.is_empty() {
                    entry["maintenance"] = bike.log.summary(today);
                }
                entry
            })
            .collect();
        let gear: Vec<Value> = self
            .gear
            .iter()
            .map(|item| without_blanks(json!({"kind": item.category.replace('_', " "), "brand": item.brand, "name": item.model, "size": item.size, "purchased": item.purchased, "note": short_note(&item.note)})))
            .collect();
        json!({
            "motorcycles": bikes,
            "gear": gear,
            // Said once here rather than in every bike's log.
            "note": "Entered by the rider on the Garage page. Due dates and distances are the rider's own, not the manufacturer's schedule.",
        })
    }
}

/// Reads one rider's stored entry. Entries written before the paddock
/// existed are a bare maintenance log; that becomes one bike with no details.
///
/// An entry that can't be read is an error, never an empty paddock: the next
/// save writes every rider's entry back, and would make the loss permanent.
fn paddock_from_stored(value: Value) -> Result<Paddock, String> {
    if value.get("bikes").is_some() || value.get("gear").is_some() {
        return serde_json::from_value(value).map_err(|error| error.to_string());
    }
    let log = serde_json::from_value::<BikeLog>(value).map_err(|error| error.to_string())?;
    if log.odometer.is_none() && log.records.is_empty() {
        return Ok(Paddock::default());
    }
    let updated_at_unix = log.updated_at_unix;
    Ok(Paddock { bikes: vec![Bike { id: "bike-1".to_owned(), log, ..Default::default() }], active_bike: None, gear: Vec::new(), updated_at_unix })
}

/// What `POST /api/garage/save` must send: the whole paddock, with both lists
/// present. A save replaces everything, so a request missing `bikes` or
/// `gear` (a typo, a half-built payload) is refused instead of being read as
/// "the rider now has none".
#[derive(Debug, Deserialize)]
pub struct PaddockSave {
    pub bikes: Vec<Bike>,
    #[serde(default)]
    pub active_bike: Option<String>,
    pub gear: Vec<GearItem>,
}

impl From<PaddockSave> for Paddock {
    fn from(save: PaddockSave) -> Self {
        Paddock { bikes: save.bikes, active_bike: save.active_bike, gear: save.gear, updated_at_unix: 0 }
    }
}

pub struct GarageStore {
    path: Option<PathBuf>,
    riders: RwLock<HashMap<String, Paddock>>,
}

impl GarageStore {
    /// Loads the store. A missing file starts empty; a damaged one stops the server.
    pub async fn load(path: PathBuf) -> Self {
        let stored: HashMap<String, Value> = crate::secure_store::load_json_or_exit(&path, "the garage file");
        let mut riders = HashMap::with_capacity(stored.len());
        for (email, value) in stored {
            match paddock_from_stored(value) {
                Ok(paddock) => {
                    riders.insert(email, paddock);
                }
                Err(error) => {
                    // Not which rider: emails stay out of logs.
                    eprintln!("Refusing to start: one rider's entry in the garage file at {} could not be read ({error}).", path.display());
                    eprintln!("Nothing was changed. Restore the file (a previous version is kept beside it as .bak), then start again.");
                    std::process::exit(78);
                }
            }
        }
        Self { path: Some(path), riders: RwLock::new(riders) }
    }

    /// A store that is never written to disk (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self { path: None, riders: RwLock::new(HashMap::new()) }
    }

    pub async fn get(&self, email: &str) -> Paddock {
        self.riders.read().await.get(&email.to_lowercase()).cloned().unwrap_or_default()
    }

    /// Replaces the rider's paddock with a validated one and returns what was stored.
    pub async fn replace(&self, email: &str, paddock: Paddock) -> Result<Paddock, String> {
        let mut paddock = paddock.validated()?;
        paddock.updated_at_unix = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0);
        self.riders.write().await.insert(email.to_lowercase(), paddock.clone());
        self.save().await;
        Ok(paddock)
    }

    /// Adds one record to a bike's log (the active bike when `bike_id` is
    /// `None`) and returns the bike's id and the record as stored. The whole
    /// paddock is validated, as when the Garage page saves it.
    pub async fn add_record(&self, email: &str, bike_id: Option<&str>, record: Record) -> Result<(String, Record), String> {
        let record_id = record.id.clone();
        let (bike_id, stored) = {
            let mut riders = self.riders.write().await;
            let mut paddock = riders.get(&email.to_lowercase()).cloned().unwrap_or_default();
            let wanted = match bike_id {
                Some(id) => id.to_owned(),
                None => paddock.active().map(|bike| bike.id.clone()).ok_or_else(|| "there is no motorcycle in the garage yet".to_owned())?,
            };
            let target = paddock.bikes.iter().position(|bike| bike.id == wanted).ok_or_else(|| "no motorcycle with that id".to_owned())?;
            paddock.bikes[target].log.records.push(record);
            let mut paddock = paddock.validated()?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0);
            paddock.updated_at_unix = now;
            paddock.bikes[target].log.updated_at_unix = now;
            let stored = paddock.bikes[target].log.records.iter().find(|stored| stored.id == record_id).cloned().ok_or_else(|| "the record was not kept".to_owned())?;
            riders.insert(email.to_lowercase(), paddock);
            (wanted, stored)
        };
        self.save().await;
        Ok((bike_id, stored))
    }

    /// Removes one record from a bike's log. Returns true if it was there.
    pub async fn remove_record(&self, email: &str, bike_id: &str, record_id: &str) -> bool {
        let removed = {
            let mut riders = self.riders.write().await;
            let Some(paddock) = riders.get_mut(&email.to_lowercase()) else { return false };
            let Some(bike) = paddock.bikes.iter_mut().find(|bike| bike.id == bike_id) else { return false };
            let before = bike.log.records.len();
            bike.log.records.retain(|record| record.id != record_id);
            let removed = bike.log.records.len() != before;
            if removed {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0);
                bike.log.updated_at_unix = now;
                paddock.updated_at_unix = now;
            }
            removed
        };
        if removed {
            self.save().await;
        }
        removed
    }

    /// The summary for Marie, or `None` when the rider has saved nothing.
    pub async fn summary(&self, email: &str) -> Option<Value> {
        let paddock = self.get(email).await;
        (!paddock.is_empty()).then(|| paddock.summary(&today()))
    }

    /// The active bike as (make, model with trim), for manual and rider-aid lookups.
    pub async fn active_bike(&self, email: &str) -> Option<(String, String)> {
        let paddock = self.get(email).await;
        let bike = paddock.active()?;
        (!bike.make.is_empty()).then(|| (bike.make.clone(), bike.model_with_trim()))
    }

    async fn save(&self) {
        let Some(path) = &self.path else { return };
        let Ok(snapshot) = serde_json::to_vec_pretty(&*self.riders.read().await) else { return };
        write_private(path, snapshot).await;
    }
}

/// Saves a data file through the secure store (encrypted when a key is set,
/// owner-only, atomic). A failure is logged; the data stays in memory.
pub async fn write_private(path: &std::path::Path, contents: Vec<u8>) {
    if let Err(error) = crate::secure_store::write_async(path, contents).await {
        tracing::error!(file = %path.display(), error = %error, "data_file_not_saved");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_ids_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for id in PARTS {
            assert!(seen.insert(id), "duplicate part id: {id}");
        }
    }

    #[test]
    fn a_log_with_no_unit_chosen_is_saved_in_miles() {
        let log: BikeLog = serde_json::from_value(serde_json::json!({"odometer": null, "unit": "", "records": [], "updated_at_unix": 1})).expect("log");
        assert_eq!(log.validated().expect("accepted").unit, "mi");
        let odd: BikeLog = serde_json::from_value(serde_json::json!({"odometer": null, "unit": "furlongs", "records": [], "updated_at_unix": 1})).expect("log");
        assert!(odd.validated().is_err());
    }

    fn record(id: &str, part: &str, kind: Kind, title: &str) -> Record {
        Record {
            id: id.to_owned(),
            part: part.to_owned(),
            kind,
            title: title.to_owned(),
            note: String::new(),
            done: false,
            date: "2026-10-01".to_owned(),
            odometer: Some(4_000),
            due_odometer: None,
            due_date: None,
        }
    }

    fn log(records: Vec<Record>) -> BikeLog {
        BikeLog { odometer: Some(5_000), unit: "mi".to_owned(), records, updated_at_unix: 0 }
    }

    #[test]
    fn dates_come_out_right() {
        assert_eq!(date_from_days(0), "1970-01-01");
        assert_eq!(date_from_days(19_782), "2024-02-29");
        assert_eq!(date_from_days(20_788), "2026-12-01");
        assert!(is_date(&today()));
    }

    #[test]
    fn refuses_unknown_parts_bad_dates_and_duplicate_ids() {
        assert!(log(vec![record("a", "flux_capacitor", Kind::Repair, "Leak")]).validated().is_err());
        let mut bad_date = record("a", "chain", Kind::Maintenance, "Lubed");
        bad_date.date = "yesterday".to_owned();
        assert!(log(vec![bad_date]).validated().is_err());
        let twice = vec![record("a", "chain", Kind::Repair, "Tight spot"), record("a", "engine", Kind::Repair, "Oil weep")];
        assert!(log(twice).validated().is_err());
        assert!(log(vec![record("a b", "chain", Kind::Repair, "Tight spot")]).validated().is_err());
        assert!(log(vec![record("a", "chain", Kind::Repair, "   ")]).validated().is_err());
        let mut wrong_unit = log(vec![]);
        wrong_unit.unit = "furlongs".to_owned();
        assert!(wrong_unit.validated().is_err());
    }

    #[test]
    fn cleans_text_and_settles_done_and_due_by_kind() {
        let mut service = record("m1", "engine", Kind::Maintenance, "  Oil and filter\u{7} ");
        service.due_odometer = Some(8_000);
        let mut repair = record("r1", "fork", Kind::Repair, "Seal weeping");
        repair.due_date = Some("2027-01-01".to_owned());
        let cleaned = log(vec![service, repair]).validated().unwrap();
        assert_eq!(cleaned.records[0].title, "Oil and filter");
        assert!(cleaned.records[0].done, "maintenance is always done");
        assert_eq!(cleaned.records[0].due_odometer, Some(8_000));
        assert!(!cleaned.records[1].done);
        assert_eq!(cleaned.records[1].due_date, None, "repairs carry no next-due");
    }

    #[test]
    fn due_uses_distance_or_date_and_only_the_latest_record_of_a_job() {
        let mut old_oil = record("m1", "engine", Kind::Maintenance, "Oil change");
        old_oil.due_odometer = Some(4_500);
        let mut new_oil = record("m2", "engine", Kind::Maintenance, "oil change");
        new_oil.date = "2026-11-20".to_owned();
        new_oil.odometer = Some(4_900);
        new_oil.due_odometer = Some(8_900);
        let mut chain = record("m3", "chain", Kind::Maintenance, "Clean and lube");
        chain.due_date = Some("2026-11-30".to_owned());
        let mut brake_fluid = record("m4", "front_brake", Kind::Maintenance, "Brake fluid");
        brake_fluid.due_date = Some("2028-01-01".to_owned());
        let bike = log(vec![old_oil, new_oil, chain, brake_fluid]).validated().unwrap();
        let due: Vec<&str> = bike.due("2026-12-01").iter().map(|record| record.id.as_str()).collect();
        assert_eq!(due, ["m3"], "the newer oil change clears the old reminder; brake fluid isn't due yet");
    }

    #[test]
    fn summary_lists_open_repairs_due_work_and_recent_work() {
        let mut fixed = record("r2", "lights", Kind::Repair, "Blown indicator bulb");
        fixed.done = true;
        let mut chain = record("m1", "chain", Kind::Maintenance, "Clean and lube");
        chain.due_odometer = Some(4_600);
        let bike = log(vec![record("r1", "front_brake", Kind::Repair, "Pads nearly worn"), fixed, chain]).validated().unwrap();
        let summary = bike.summary("2026-12-01");
        assert_eq!(summary["repairs_needed"].as_array().unwrap().len(), 1);
        assert_eq!(summary["repairs_needed"][0]["part"], "front brake");
        assert_eq!(summary["maintenance_due"][0]["what"], "Clean and lube");
        assert_eq!(summary["recent_work"].as_array().unwrap().len(), 2);
        assert_eq!(summary["unit"], "miles");
    }

    #[test]
    fn long_lists_and_notes_are_cut_for_marie_with_counts() {
        let repairs: Vec<Record> = (0..14).map(|n| record(&format!("r{n}"), "chain", Kind::Repair, &format!("Job {n}"))).collect();
        let mut noted = record("m1", "engine", Kind::Maintenance, "Oil change");
        noted.note = "x".repeat(400);
        let mut records = repairs;
        records.push(noted);
        let summary = log(records).validated().unwrap().summary("2026-12-01");
        assert_eq!(summary["repairs_needed"].as_array().unwrap().len(), SUMMARY_LIST_MAX);
        assert_eq!(summary["repairs_needed_count"], 14);
        assert!(summary.get("maintenance_due_count").is_none());
        let note = summary["recent_work"][0]["note"].as_str().unwrap();
        assert_eq!(note.chars().count(), SUMMARY_NOTE_CHARS + 1, "cut, with an ellipsis");
        assert!(summary["repairs_needed"][0].get("note").is_none(), "empty notes are left out");
        assert!(summary["repairs_needed"][0].get("due_date").is_none(), "as are missing dates");
    }

    fn bike(id: &str, records: Vec<Record>) -> Bike {
        Bike { id: id.to_owned(), year: 2025, make: "Yamaha".to_owned(), model: "MT-10".to_owned(), trim: "SP".to_owned(), nickname: String::new(), log: log(records) }
    }

    fn gear(id: &str, category: &str) -> GearItem {
        GearItem { id: id.to_owned(), category: category.to_owned(), brand: "Acme".to_owned(), model: "Roadster".to_owned(), size: "M".to_owned(), purchased: None, note: String::new() }
    }

    fn paddock(bikes: Vec<Bike>, gear: Vec<GearItem>) -> Paddock {
        Paddock { bikes, active_bike: None, gear, updated_at_unix: 0 }
    }

    #[test]
    fn paddock_refuses_bad_bikes_and_gear() {
        assert!(paddock(vec![bike("a", vec![]), bike("a", vec![])], vec![]).validated().is_err(), "repeated bike id");
        let mut old = bike("a", vec![]);
        old.year = 1492;
        assert!(paddock(vec![old], vec![]).validated().is_err());
        assert!(paddock(vec![bike("a", vec![record("r", "warp_core", Kind::Repair, "x")])], vec![]).validated().is_err(), "the bike's log is checked too");
        assert!(paddock(vec![], vec![gear("g", "cape")]).validated().is_err());
        let mut nameless = gear("g", "helmet");
        nameless.brand.clear();
        nameless.model = "  ".to_owned();
        assert!(paddock(vec![], vec![nameless]).validated().is_err());
        assert!(paddock((0..13).map(|n| bike(&format!("b{n}"), vec![])).collect(), vec![]).validated().is_err());
    }

    #[test]
    fn a_paddock_saved_with_the_old_model_shape_and_colour_still_loads() {
        // Bikes saved while the Garage had a 3D model carry `style` and `color`; they are ignored now.
        let old = serde_json::json!({"bikes": [{"id": "a", "year": 2025, "make": "Yamaha", "model": "MT-10", "style": "sport", "color": "#1f6feb"}], "active_bike": "a"});
        let paddock: Paddock = serde_json::from_value(old).expect("old paddocks must still load");
        let saved = serde_json::to_value(paddock.validated().unwrap()).unwrap();
        assert_eq!(saved["bikes"][0]["model"], "MT-10");
        assert!(saved["bikes"][0].get("style").is_none() && saved["bikes"][0].get("color").is_none());
    }

    #[test]
    fn the_active_bike_is_the_chosen_one_or_the_first() {
        let mut two = paddock(vec![bike("a", vec![]), bike("b", vec![])], vec![]);
        assert_eq!(two.active().unwrap().id, "a");
        two.active_bike = Some("b".to_owned());
        assert_eq!(two.clone().validated().unwrap().active().unwrap().id, "b");
        two.active_bike = Some("sold".to_owned());
        assert_eq!(two.validated().unwrap().active().unwrap().id, "a", "a removed bike can't stay active");
        assert_eq!(bike("a", vec![]).name(), "2025 Yamaha MT-10 SP");
        assert_eq!(Bike::default().name(), "Motorcycle");
    }

    #[test]
    fn paddock_summary_names_bikes_logs_and_gear() {
        let mut second = bike("b", vec![]);
        second.make = "Ducati".to_owned();
        second.model = "Monster".to_owned();
        second.trim.clear();
        second.log = BikeLog::default();
        let summary = paddock(vec![bike("a", vec![record("r1", "chain", Kind::Repair, "Tight spot")]), second], vec![gear("g", "airbag_vest")]).validated().unwrap().summary("2026-12-01");
        assert_eq!(summary["motorcycles"][0]["name"], "2025 Yamaha MT-10 SP");
        assert_eq!(summary["motorcycles"][0]["active"], true);
        assert_eq!(summary["motorcycles"][0]["maintenance"]["repairs_needed"][0]["what"], "Tight spot");
        assert_eq!(summary["motorcycles"][1]["active"], false);
        assert!(summary["motorcycles"][1].get("maintenance").is_none(), "nothing logged on the second bike");
        assert_eq!(summary["gear"][0]["kind"], "airbag vest");
    }

    #[test]
    fn a_log_saved_before_the_paddock_becomes_one_bike() {
        let old = serde_json::to_value(log(vec![record("r1", "chain", Kind::Repair, "Tight spot")])).unwrap();
        let converted = paddock_from_stored(old).unwrap();
        assert_eq!(converted.bikes.len(), 1);
        assert_eq!(converted.bikes[0].log.records[0].title, "Tight spot");
        assert!(converted.validated().is_ok());
        assert!(paddock_from_stored(json!({"unit": "mi", "records": []})).unwrap().bikes.is_empty());
        let current = serde_json::to_value(paddock(vec![bike("a", vec![])], vec![gear("g", "helmet")])).unwrap();
        assert_eq!(paddock_from_stored(current).unwrap().gear.len(), 1);
    }

    #[test]
    fn a_damaged_rider_entry_is_an_error_not_an_empty_paddock() {
        assert!(paddock_from_stored(json!({"bikes": "damaged", "gear": []})).is_err());
        assert!(paddock_from_stored(json!({"bikes": [{"id": 7}], "gear": []})).is_err());
        assert!(paddock_from_stored(json!({"unit": "mi", "records": "damaged"})).is_err(), "a damaged old-format log too");
    }

    #[test]
    fn a_save_must_carry_both_lists() {
        let whole = serde_json::from_value::<PaddockSave>(json!({"bikes": [], "gear": []}));
        assert!(whole.is_ok(), "an explicitly empty paddock is a valid save");
        for partial in [json!({}), json!({"bikes": []}), json!({"gear": []}), json!({"bike": [], "gear": []})] {
            assert!(serde_json::from_value::<PaddockSave>(partial.clone()).is_err(), "{partial} must be refused");
        }
    }

    #[test]
    fn notes_keep_their_line_breaks_but_not_other_control_characters() {
        let mut service = record("m1", "engine", Kind::Maintenance, "Oil change");
        service.note = "  Used 10W-40\r\nFilter was tight\u{7}\tnext time bring the strap wrench  ".to_owned();
        let cleaned = log(vec![service]).validated().unwrap();
        assert_eq!(cleaned.records[0].note, "Used 10W-40\nFilter was tightnext time bring the strap wrench");
        assert_eq!(cleaned.records[0].title, "Oil change");
    }

    #[tokio::test]
    async fn each_rider_has_their_own_paddock() {
        let store = GarageStore::in_memory();
        assert!(store.summary("a@example.com").await.is_none());
        let saved = store.replace("A@example.com", paddock(vec![bike("a", vec![record("r1", "chain", Kind::Repair, "Tight spot")])], vec![])).await.unwrap();
        assert!(saved.updated_at_unix > 0);
        assert_eq!(store.get("a@example.com").await.bikes.len(), 1);
        assert!(store.get("b@example.com").await.bikes.is_empty());
        assert!(store.replace("b@example.com", paddock(vec![], vec![gear("g", "cape")])).await.is_err());
        assert!(store.summary("a@example.com").await.is_some());
        assert_eq!(store.active_bike("a@example.com").await, Some(("Yamaha".to_owned(), "MT-10 SP".to_owned())));
        assert_eq!(store.active_bike("b@example.com").await, None);
    }

    #[tokio::test]
    async fn one_record_can_be_added_to_a_bike_and_taken_back() {
        let store = GarageStore::in_memory();
        assert!(store.add_record("a@example.com", None, record("r1", "chain", Kind::Maintenance, "Lubed")).await.is_err(), "no motorcycle yet");
        store.replace("a@example.com", paddock(vec![bike("a", vec![]), bike("b", vec![])], vec![])).await.unwrap();
        let (bike_id, stored) = store.add_record("A@example.com", None, record("r1", "chain", Kind::Maintenance, "  Lubed  ")).await.unwrap();
        assert_eq!((bike_id.as_str(), stored.title.as_str(), stored.done), ("a", "Lubed", true));
        store.add_record("a@example.com", Some("b"), record("r2", "engine", Kind::Repair, "Oil weep")).await.unwrap();
        assert!(store.add_record("a@example.com", Some("zz"), record("r3", "engine", Kind::Repair, "x")).await.is_err());
        assert!(store.add_record("a@example.com", None, record("r1", "chain", Kind::Maintenance, "Again")).await.is_err(), "a repeated id is refused");
        assert!(store.add_record("a@example.com", None, record("r4", "wings", Kind::Maintenance, "x")).await.is_err(), "an unknown part is refused");
        let now = store.get("a@example.com").await;
        assert_eq!((now.bikes[0].log.records.len(), now.bikes[1].log.records.len()), (1, 1), "a refused record changes nothing");
        assert!(!store.remove_record("b@example.com", "a", "r1").await, "another rider can't remove it");
        assert!(store.remove_record("a@example.com", "a", "r1").await);
        assert!(!store.remove_record("a@example.com", "a", "r1").await);
        assert!(store.get("a@example.com").await.bikes[0].log.records.is_empty());
    }

    #[tokio::test]
    async fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("surface-garage-test-{}", std::process::id()));
        let path = dir.join("garage.json");
        let store = GarageStore::load(path.clone()).await;
        store.replace("a@example.com", paddock(vec![bike("a", vec![record("r1", "chain", Kind::Repair, "Tight spot")])], vec![gear("g", "boots")])).await.unwrap();
        let reloaded = GarageStore::load(path).await;
        let back = reloaded.get("a@example.com").await;
        assert_eq!(back.bikes[0].log.records[0].title, "Tight spot");
        assert_eq!(back.gear[0].category, "boots");
        let _ = std::fs::remove_dir_all(dir);
    }
}
