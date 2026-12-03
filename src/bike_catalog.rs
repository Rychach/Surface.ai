//! Years, makes and models for the paddock's "add a motorcycle" dropdowns.
//!
//! Each dropdown filters the next: pick a year, get the makes that sold
//! motorcycles that year; pick a make, get its models for that year. The
//! data is the US NHTSA vPIC vehicle database (public, no key):
//! <https://vpic.nhtsa.dot.gov/api/>. Nothing here is typed in by hand
//! except the list of brands to offer, so no model names or years are made up.
//!
//! vPIC is queried from the server, not the page, so answers can be cached
//! (model line-ups for a past year don't change) and the make sent upstream
//! is always one from the list below, never free text from a request.
//!
//! Limits worth knowing: vPIC files quads and side-by-sides under
//! "motorcycle" too, and lists base models without trims (MT-10, not MT-10
//! SP), so the page has a separate free-text trim field.

use futures_util::{stream, StreamExt};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

/// The oldest model year offered.
pub const FIRST_YEAR: u16 = 1970;

/// A brand offered in the make dropdown.
struct Brand {
    /// Shown to the rider and stored on the bike.
    name: &'static str,
    /// vPIC make names that count as this brand (matched by prefix), since a
    /// search for "Indian" also returns unrelated makes containing the word.
    vpic_prefixes: &'static [&'static str],
}

const fn brand(name: &'static str, vpic_prefixes: &'static [&'static str]) -> Brand {
    Brand { name, vpic_prefixes }
}

/// Every name here was checked against vPIC on 2026-12-01.
const BRANDS: [Brand; 44] = [
    brand("Aprilia", &["APRILIA"]),
    brand("Arch", &["ARCH MOTORCYCLE"]),
    brand("Benelli", &["BENELLI"]),
    brand("Beta", &["BETA"]),
    brand("Bimota", &["BIMOTA"]),
    brand("BMW", &["BMW"]),
    brand("Buell", &["BUELL"]),
    brand("Cake", &["CAKE"]),
    brand("Can-Am", &["CAN-AM"]),
    brand("CFMOTO", &["CFMOTO"]),
    brand("Ducati", &["DUCATI"]),
    brand("Energica", &["ENERGICA"]),
    brand("Fantic", &["FANTIC"]),
    brand("GASGAS", &["GASGAS"]),
    brand("Genuine", &["GENUINE"]),
    brand("Harley-Davidson", &["HARLEY-DAVIDSON"]),
    brand("Honda", &["HONDA"]),
    brand("Husaberg", &["HUSABERG"]),
    brand("Husqvarna", &["HUSQVARNA"]),
    brand("Hyosung", &["HYOSUNG"]),
    brand("Indian", &["INDIAN MOTORCYCLE"]),
    brand("Janus", &["JANUS"]),
    brand("Kawasaki", &["KAWASAKI"]),
    brand("Kove", &["KOVE"]),
    brand("KTM", &["KTM"]),
    brand("Kymco", &["KYMCO"]),
    brand("LiveWire", &["LIVEWIRE"]),
    brand("Moto Guzzi", &["MOTO GUZZI"]),
    brand("Moto Morini", &["MOTO MORINI"]),
    brand("MV Agusta", &["MV AGUSTA"]),
    brand("Norton", &["NORTON"]),
    brand("Piaggio", &["PIAGGIO"]),
    brand("Royal Alloy", &["ROYAL ALLOY"]),
    brand("Royal Enfield", &["ROYAL ENFIELD"]),
    brand("Sherco", &["SHERCO"]),
    brand("Stark", &["STARK FUTURE"]),
    brand("Surron", &["SURRON"]),
    brand("Suzuki", &["SUZUKI"]),
    brand("SYM", &["SYM"]),
    brand("Triumph", &["TRIUMPH"]),
    brand("Ural", &["URAL"]),
    brand("Vespa", &["VESPA", "PIAGGIO AND VESPA"]),
    brand("Victory", &["VICTORY"]),
    brand("Yamaha", &["YAMAHA"]),
];
// Zero is searched as "Zero Motorcycles" so "Zero Engineering" doesn't match.
const ZERO: Brand = brand("Zero", &["ZERO MOTORCYCLES"]);

fn find_brand(name: &str) -> Option<&'static Brand> {
    BRANDS.iter().chain(std::iter::once(&ZERO)).find(|brand| brand.name.eq_ignore_ascii_case(name.trim()))
}

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .user_agent("surface-app")
        .build()
        .unwrap_or_default()
});
/// (year, brand name) -> model names. Kept for the life of the process.
static MODELS: LazyLock<RwLock<HashMap<(u16, &'static str), Vec<String>>>> = LazyLock::new(|| RwLock::new(HashMap::new()));

/// The newest model year offered: next year's bikes are on sale by autumn.
pub fn last_year() -> u16 {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0);
    // Close enough for a dropdown: average year length, no calendar needed.
    (1970 + seconds / 31_556_952) as u16 + 1
}

pub fn year_is_offered(year: u16) -> bool {
    (FIRST_YEAR..=last_year()).contains(&year)
}

/// Model names from a vPIC `GetModelsForMakeYear` reply, keeping only rows
/// whose make is really this brand; sorted, without repeats.
fn models_from_reply(reply: &serde_json::Value, brand: &Brand) -> Vec<String> {
    let mut models: Vec<String> = reply
        .get("Results")
        .and_then(|results| results.as_array())
        .map(|rows| {
            rows.iter()
                .filter(|row| {
                    let make = row.get("Make_Name").and_then(|value| value.as_str()).unwrap_or("").to_uppercase();
                    brand.vpic_prefixes.iter().any(|prefix| make.starts_with(prefix))
                })
                .filter_map(|row| row.get("Model_Name").and_then(|value| value.as_str()))
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty() && name.len() <= 60)
                .collect()
        })
        .unwrap_or_default();
    models.sort_by_key(|name| name.to_lowercase());
    models.dedup_by_key(|name| name.to_lowercase());
    models
}

async fn models_for(year: u16, brand: &'static Brand) -> Result<Vec<String>, String> {
    if let Some(models) = MODELS.read().await.get(&(year, brand.name)) {
        return Ok(models.clone());
    }
    // The search term is the first accepted vPIC name, from the fixed list above.
    let term = urlencoding::encode(brand.vpic_prefixes[0]).into_owned();
    let url = format!("https://vpic.nhtsa.dot.gov/api/vehicles/GetModelsForMakeYear/make/{term}/modelyear/{year}/vehicletype/motorcycle?format=json");
    let response = CLIENT.get(url).send().await.map_err(|error| format!("vPIC unreachable: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("vPIC answered {}", response.status()));
    }
    let reply = response.json::<serde_json::Value>().await.map_err(|error| format!("vPIC reply unreadable: {error}"))?;
    let models = models_from_reply(&reply, brand);
    MODELS.write().await.insert((year, brand.name), models.clone());
    Ok(models)
}

/// Models of `make` sold in `year`. `make` must be one of the offered brands.
pub async fn models(year: u16, make: &str) -> Result<Vec<String>, String> {
    if !year_is_offered(year) {
        return Err("That year isn't offered.".to_owned());
    }
    let brand = find_brand(make).ok_or("That make isn't in the list.")?;
    models_for(year, brand).await
}

/// The brands that have at least one model listed for `year`.
pub async fn makes(year: u16) -> Result<Vec<&'static str>, String> {
    if !year_is_offered(year) {
        return Err("That year isn't offered.".to_owned());
    }
    type Answer = (&'static str, Result<Vec<String>, String>);
    // Boxed so the futures have one nameable, `Send` type (this runs inside
    // the request handler's spawned task). Eight lookups at a time.
    let lookups: Vec<std::pin::Pin<Box<dyn std::future::Future<Output = Answer> + Send>>> = BRANDS
        .iter()
        .chain(std::iter::once(&ZERO))
        .map(|brand| -> std::pin::Pin<Box<dyn std::future::Future<Output = Answer> + Send>> { Box::pin(async move { (brand.name, models_for(year, brand).await) }) })
        .collect();
    let answers: Vec<Answer> = stream::iter(lookups).buffer_unordered(8).collect().await;
    // If the database can't be reached at all, say so rather than show an empty list.
    if answers.iter().all(|(_, answer)| answer.is_err()) {
        return Err(answers.into_iter().find_map(|(_, answer)| answer.err()).unwrap_or_default());
    }
    let mut makes: Vec<&'static str> = answers.into_iter().filter(|(_, answer)| answer.as_ref().is_ok_and(|models| !models.is_empty())).map(|(name, _)| name).collect();
    makes.sort_by_key(|name| name.to_lowercase());
    Ok(makes)
}

/// The address form of a model name on a maker's site: "YZF-R1M" ->
/// "yzf-r1m", "MT-10" + "SP" -> "mt-10-sp". Only letters, digits and single
/// hyphens, so nothing typed by a rider can change where the request goes.
fn page_slug(model: &str, trim: &str) -> String {
    let mut slug = String::new();
    for character in format!("{model} {trim}").trim().to_lowercase().chars() {
        let character = match character {
            'é' | 'è' | 'ê' => 'e',
            other => other,
        };
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').chars().take(40).collect()
}

/// (make, slug) -> the page's address, or `None` when the maker has no such page.
static OFFICIAL_PAGES: LazyLock<RwLock<HashMap<String, Option<String>>>> = LazyLock::new(|| RwLock::new(HashMap::new()));

/// The maker's own page for a model, where their official photos and 360°
/// view live. Surface links to it; it never copies the maker's images, which
/// are theirs to license. Only Yamaha's site layout is known so far. The page
/// is checked once so riders aren't sent to a broken link.
pub async fn official_page(make: &str, model: &str, trim: &str) -> Option<String> {
    if !make.trim().eq_ignore_ascii_case("yamaha") {
        return None;
    }
    official_yamaha_page(model, trim).await
}

/// 360° tours of particular models hosted by others, by (year, make, model
/// with spaces and punctuation removed). Linked, never embedded or copied:
/// the tour host only lets its own dealers' sites show it in a frame.
/// A tour of one dealer's bike can be taken down, so each is checked before
/// it is offered.
const KNOWN_TOURS: [(u16, &str, &str, &str); 1] = [(2022, "kawasaki", "klr650", "https://tours.motorstreet360.com/ML5KLEG17NDA00876")];

fn known_tour(year: u16, make: &str, model: &str) -> Option<&'static str> {
    let squash = |text: &str| text.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>();
    let (make, model) = (squash(make), squash(model));
    KNOWN_TOURS.iter().find(|(tour_year, tour_make, tour_model, _)| *tour_year == year && *tour_make == make && *tour_model == model).map(|(_, _, _, url)| *url)
}

/// Where a rider can see this bike in 360°: the maker's own page, or a
/// known tour of that model. `None` when there is none or it is unreachable.
pub async fn view_360(year: u16, make: &str, model: &str, trim: &str) -> Option<String> {
    if let Some(page) = official_page(make, model, trim).await {
        return Some(page);
    }
    let tour = known_tour(year, make, model)?;
    if let Some(known) = OFFICIAL_PAGES.read().await.get(tour) {
        return known.clone();
    }
    let found = match CLIENT.get(tour).header("User-Agent", "Mozilla/5.0 (compatible; surface-app)").send().await {
        Ok(response) => response.status().is_success(),
        Err(_) => return None,
    };
    OFFICIAL_PAGES.write().await.insert(tour.to_owned(), found.then(|| tour.to_owned()));
    found.then(|| tour.to_owned())
}

async fn official_yamaha_page(model: &str, trim: &str) -> Option<String> {
    // With the version first ("mt-10-sp"), then the base model ("mt-10").
    let mut slugs = vec![page_slug(model, trim), page_slug(model, "")];
    slugs.dedup();
    for slug in slugs.into_iter().filter(|slug| slug.len() >= 2) {
        if let Some(known) = OFFICIAL_PAGES.read().await.get(&slug) {
            match known {
                Some(url) => return Some(url.clone()),
                None => continue,
            }
        }
        let url = format!("https://yamahamotorsports.com/models/{slug}");
        // A browser-like agent: the site refuses unidentified clients.
        let found = match CLIENT.get(&url).header("User-Agent", "Mozilla/5.0 (compatible; surface-app)").send().await {
            Ok(response) => response.status().is_success(),
            // Unreachable now: don't remember a failure as "no such page".
            Err(_) => return None,
        };
        OFFICIAL_PAGES.write().await.insert(slug, found.then(|| url.clone()));
        if found {
            return Some(url);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn brands_are_found_whatever_the_case_and_nothing_else_is() {
        assert_eq!(find_brand("yamaha").unwrap().name, "Yamaha");
        assert_eq!(find_brand(" Harley-Davidson ").unwrap().name, "Harley-Davidson");
        assert_eq!(find_brand("ZERO").unwrap().name, "Zero");
        assert!(find_brand("../../etc/passwd").is_none());
        assert!(find_brand("").is_none());
    }

    #[test]
    fn brand_names_are_unique_and_sorted_for_the_dropdown() {
        let names: Vec<String> = BRANDS.iter().map(|brand| brand.name.to_lowercase()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(names, sorted);
    }

    #[test]
    fn only_the_brands_own_models_are_kept() {
        let reply = json!({"Results": [
            {"Make_Name": "INDIAN MOTORCYCLE", "Model_Name": "Scout "},
            {"Make_Name": "INDIAN MOTORCYCLE", "Model_Name": "Chief"},
            {"Make_Name": "INDIAN MOTORCYCLE", "Model_Name": "scout"},
            {"Make_Name": "INDIAN LARRY LEGACY", "Model_Name": "Custom"},
            {"Make_Name": "PERFORMANCE INDIAN", "Model_Name": "Other"},
            {"Make_Name": "INDIAN MOTORCYCLE", "Model_Name": ""}
        ]});
        assert_eq!(models_from_reply(&reply, find_brand("Indian").unwrap()), ["Chief", "Scout"]);
        assert!(models_from_reply(&json!({"Results": null}), find_brand("Indian").unwrap()).is_empty());
    }

    #[test]
    fn model_names_become_safe_page_addresses() {
        assert_eq!(page_slug("YZF-R1M", ""), "yzf-r1m");
        assert_eq!(page_slug("MT-10", "SP"), "mt-10-sp");
        assert_eq!(page_slug("Ténéré 700", ""), "tenere-700");
        assert_eq!(page_slug("  XV250 (Virago 250/V-Star 250) ", ""), "xv250-virago-250-v-star-250");
        // Nothing a rider types can leave the /models/ folder or add a query.
        for hostile in ["../../admin", "r1m?x=1#y", "r1m/../../etc", "a%2f..%2fb", "r1m\r\nHost: evil"] {
            let slug = page_slug(hostile, "");
            assert!(slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'), "{slug}");
        }
        assert!(page_slug(&"x".repeat(200), "").len() <= 40);
    }

    #[test]
    fn a_known_tour_matches_its_exact_year_make_and_model_however_it_is_written() {
        for model in ["KLR 650", "KLR650", "klr-650", "KLR®650"] {
            assert!(known_tour(2022, "Kawasaki", model).is_some_and(|url| url.starts_with("https://tours.motorstreet360.com/")), "{model}");
        }
        assert_eq!(known_tour(2023, "Kawasaki", "KLR 650"), None, "another year is another bike");
        assert_eq!(known_tour(2022, "Kawasaki", "KLR 650 Adventure"), None);
        assert_eq!(known_tour(2022, "Honda", "KLR 650"), None);
    }

    #[tokio::test]
    async fn only_known_makers_get_an_official_page_lookup() {
        assert_eq!(official_page("Acme", "Rocket", "").await, None);
        assert_eq!(official_page("Yamaha", "", "").await, None, "no model, no request");
    }

    #[test]
    fn years_run_from_1970_to_next_year() {
        assert!(year_is_offered(1970) && year_is_offered(2026) && year_is_offered(last_year()));
        assert!(!year_is_offered(1969) && !year_is_offered(last_year() + 1));
        assert!((2027..2100).contains(&last_year()));
    }

    #[tokio::test]
    async fn bad_years_and_unknown_makes_are_refused_without_a_request() {
        assert!(models(1900, "Yamaha").await.is_err());
        assert!(models(2025, "Acme Rockets").await.is_err());
        assert!(makes(3000).await.is_err());
    }
}
