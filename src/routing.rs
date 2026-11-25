//! Turns the rider's spoken navigation requests into links that open their
//! maps app: directions to a place, with optional stops and "avoid" options,
//! and searches for places nearby.
//!
//! The maps apps decide the actual route and give the turn-by-turn guidance;
//! nothing here controls a navigation session once it is running. "Changing the
//! route" therefore means reopening directions with the new settings.
//!
//! Only Google Maps links can carry route options (stops, avoid highways /
//! tolls / ferries). For requests that need them, [`effective_provider`] falls
//! back to Google Maps and says so, instead of silently ignoring the request.
//!
//! The phone only opens links that pass [`is_allowed_link`], so a mistaken or
//! malicious link can never send it to an arbitrary site.

use serde::Serialize;
use url::Url;

pub const MAX_STOPS: usize = 5;
pub const MAX_TEXT_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    AppleMaps,
    GoogleMaps,
    Waze,
    Coyote,
}

impl Provider {
    /// Parse the raw value the apps store (`apple_maps`, `google_maps`, ...).
    pub fn from_raw(raw: &str) -> Provider {
        match raw {
            "apple_maps" => Provider::AppleMaps,
            "waze" => Provider::Waze,
            "coyote" => Provider::Coyote,
            _ => Provider::GoogleMaps,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::AppleMaps => "Apple Maps",
            Provider::GoogleMaps => "Google Maps",
            Provider::Waze => "Waze",
            Provider::Coyote => "Coyote",
        }
    }

    fn supports_route_options(self) -> bool {
        self == Provider::GoogleMaps
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Avoid {
    Highways,
    Tolls,
    Ferries,
}

impl Avoid {
    pub fn parse(value: &str) -> Option<Avoid> {
        match value.trim().to_lowercase().as_str() {
            "highways" | "highway" | "motorways" | "motorway" | "freeways" | "freeway" => Some(Avoid::Highways),
            "tolls" | "toll" | "toll_roads" => Some(Avoid::Tolls),
            "ferries" | "ferry" => Some(Avoid::Ferries),
            _ => None,
        }
    }

    fn param(self) -> &'static str {
        match self {
            Avoid::Highways => "highways",
            Avoid::Tolls => "tolls",
            Avoid::Ferries => "ferries",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct RoutePlan {
    pub destination: String,
    pub stops: Vec<String>,
    pub avoid: Vec<Avoid>,
}

impl RoutePlan {
    pub fn needs_route_options(&self) -> bool {
        !self.stops.is_empty() || !self.avoid.is_empty()
    }
}

/// The route the assistant last opened in the rider's maps app.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActiveRoute {
    pub plan: RoutePlan,
    pub provider: Provider,
}

/// Choose the app that can actually honour the request, with a plain-language
/// note whenever it differs from the rider's usual app.
pub fn effective_provider(requested: Provider, plan: &RoutePlan) -> (Provider, Option<String>) {
    if requested == Provider::Coyote {
        return (Provider::GoogleMaps, Some("Coyote has no navigation link, so I used Google Maps.".to_owned()));
    }
    if plan.needs_route_options() && !requested.supports_route_options() {
        return (
            Provider::GoogleMaps,
            Some(format!("{} can't take stops or route preferences from a voice link, so I used Google Maps for this route.", requested.label())),
        );
    }
    (requested, None)
}

fn enc(text: &str) -> String {
    urlencoding::encode(text.trim()).into_owned()
}

/// A link that opens directions in the chosen app.
pub fn route_link(provider: Provider, plan: &RoutePlan) -> String {
    let destination = enc(&plan.destination);
    match provider {
        Provider::Waze => format!("https://waze.com/ul?q={destination}&navigate=yes"),
        Provider::AppleMaps => format!("https://maps.apple.com/?daddr={destination}&dirflg=d"),
        Provider::GoogleMaps | Provider::Coyote => {
            let mut link = format!("https://www.google.com/maps/dir/?api=1&destination={destination}&travelmode=driving");
            if !plan.stops.is_empty() {
                let stops: Vec<String> = plan.stops.iter().map(|stop| enc(stop)).collect();
                link.push_str(&format!("&waypoints={}", stops.join("%7C")));
            }
            if !plan.avoid.is_empty() {
                let avoid: Vec<&str> = plan.avoid.iter().map(|avoid| avoid.param()).collect();
                link.push_str(&format!("&avoid={}", avoid.join("%7C")));
            }
            link
        }
    }
}

/// A link that opens a "find this near me" search in the chosen app. With the
/// rider's position (`near`), the search is centred on it instead of on
/// wherever the maps app last looked.
pub fn search_link(provider: Provider, query: &str, near: Option<(f64, f64)>) -> String {
    let query = enc(query);
    let near = near.filter(|(lat, lon)| lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0);
    match (provider, near) {
        (Provider::Waze, Some((lat, lon))) => format!("https://waze.com/ul?q={query}&ll={lat:.5},{lon:.5}"),
        (Provider::Waze, None) => format!("https://waze.com/ul?q={query}"),
        (Provider::AppleMaps, Some((lat, lon))) => format!("https://maps.apple.com/?q={query}&sll={lat:.5},{lon:.5}"),
        (Provider::AppleMaps, None) => format!("https://maps.apple.com/?q={query}"),
        (Provider::GoogleMaps | Provider::Coyote, Some((lat, lon))) => {
            format!("https://www.google.com/maps/search/{query}/@{lat:.5},{lon:.5},14z")
        }
        (Provider::GoogleMaps | Provider::Coyote, None) => format!("https://www.google.com/maps/search/?api=1&query={query}"),
    }
}

/// The only links a phone may open on the assistant's say-so: https links to
/// the three maps services, nothing else.
pub fn is_allowed_link(link: &str) -> bool {
    let Ok(url) = Url::parse(link) else { return false };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return false;
    }
    match url.host_str() {
        Some("www.google.com") => url.path().starts_with("/maps"),
        Some("maps.apple.com") => true,
        Some("waze.com") | Some("www.waze.com") => url.path().starts_with("/ul"),
        _ => false,
    }
}

/// Trim spoken text and refuse anything empty, oversized, or containing control characters.
pub fn clean_text(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS || text.chars().any(char::is_control) {
        return None;
    }
    Some(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(destination: &str) -> RoutePlan {
        RoutePlan { destination: destination.into(), ..Default::default() }
    }

    #[test]
    fn google_links_carry_stops_and_avoid_options() {
        let route = RoutePlan {
            destination: "Eiffel Tower, Paris".into(),
            stops: vec!["Gare du Nord".into(), "Louvre".into()],
            avoid: vec![Avoid::Highways, Avoid::Tolls],
        };
        let link = route_link(Provider::GoogleMaps, &route);
        assert!(link.starts_with("https://www.google.com/maps/dir/?api=1&destination=Eiffel%20Tower%2C%20Paris"));
        assert!(link.contains("&waypoints=Gare%20du%20Nord%7CLouvre"));
        assert!(link.contains("&avoid=highways%7Ctolls"));
    }

    #[test]
    fn waze_and_apple_links_are_plain_directions() {
        assert_eq!(route_link(Provider::Waze, &plan("Main St")), "https://waze.com/ul?q=Main%20St&navigate=yes");
        assert_eq!(route_link(Provider::AppleMaps, &plan("Main St")), "https://maps.apple.com/?daddr=Main%20St&dirflg=d");
    }

    #[test]
    fn spoken_text_cannot_inject_extra_url_parameters() {
        let link = route_link(Provider::GoogleMaps, &plan("home&avoid=nothing#frag"));
        assert!(link.contains("destination=home%26avoid%3Dnothing%23frag"), "{link}");
        assert!(is_allowed_link(&link));
    }

    #[test]
    fn route_options_move_to_google_maps_with_an_explanation() {
        let mut route = plan("Lisbon");
        let (same, note) = effective_provider(Provider::Waze, &route);
        assert_eq!((same, note), (Provider::Waze, None));

        route.avoid = vec![Avoid::Highways];
        let (provider, note) = effective_provider(Provider::Waze, &route);
        assert_eq!(provider, Provider::GoogleMaps);
        assert!(note.unwrap().contains("Waze"));
        assert_eq!(effective_provider(Provider::GoogleMaps, &route), (Provider::GoogleMaps, None));

        let (coyote, note) = effective_provider(Provider::Coyote, &plan("Lisbon"));
        assert_eq!(coyote, Provider::GoogleMaps);
        assert!(note.unwrap().contains("Coyote"));
    }

    #[test]
    fn search_links_open_a_nearby_search() {
        assert_eq!(search_link(Provider::GoogleMaps, "gas station", None), "https://www.google.com/maps/search/?api=1&query=gas%20station");
        assert_eq!(search_link(Provider::AppleMaps, "gas station", None), "https://maps.apple.com/?q=gas%20station");
        assert_eq!(search_link(Provider::Waze, "gas station", None), "https://waze.com/ul?q=gas%20station");
    }

    #[test]
    fn search_links_centre_on_the_rider_when_known() {
        let here = Some((37.422, -122.0841));
        assert_eq!(search_link(Provider::GoogleMaps, "gas station", here), "https://www.google.com/maps/search/gas%20station/@37.42200,-122.08410,14z");
        assert_eq!(search_link(Provider::AppleMaps, "gas station", here), "https://maps.apple.com/?q=gas%20station&sll=37.42200,-122.08410");
        assert_eq!(search_link(Provider::Waze, "gas station", here), "https://waze.com/ul?q=gas%20station&ll=37.42200,-122.08410");
        for provider in [Provider::GoogleMaps, Provider::AppleMaps, Provider::Waze] {
            assert!(is_allowed_link(&search_link(provider, "gas station", here)));
        }
        // Nonsense coordinates fall back to a plain search.
        assert_eq!(search_link(Provider::Waze, "gas", Some((f64::NAN, 0.0))), "https://waze.com/ul?q=gas");
    }

    #[test]
    fn only_maps_links_are_allowed() {
        for ok in [
            "https://www.google.com/maps/dir/?api=1&destination=Paris",
            "https://maps.apple.com/?daddr=Paris&dirflg=d",
            "https://waze.com/ul?q=Paris&navigate=yes",
            "https://www.waze.com/ul?q=Paris",
        ] {
            assert!(is_allowed_link(ok), "{ok} should be allowed");
        }
        for bad in [
            "http://www.google.com/maps/dir/?api=1&destination=Paris",
            "https://www.google.com/search?q=cheap+flights",
            "https://evil.example/maps/dir/",
            "https://www.google.com.evil.example/maps/",
            "https://www.google.com@evil.example/maps/",
            "https://www.google.com:8443/maps/",
            "javascript:alert(1)",
            "tel:+15550102222",
            "sms:+15550102222",
            "comgooglemaps://?daddr=Paris",
            "not a link",
        ] {
            assert!(!is_allowed_link(bad), "{bad} must be refused");
        }
    }

    #[test]
    fn avoid_options_accept_everyday_words() {
        assert_eq!(Avoid::parse("motorways"), Some(Avoid::Highways));
        assert_eq!(Avoid::parse("Toll"), Some(Avoid::Tolls));
        assert_eq!(Avoid::parse("ferry"), Some(Avoid::Ferries));
        assert_eq!(Avoid::parse("bridges"), None);
    }

    #[test]
    fn spoken_text_is_cleaned_and_bounded() {
        assert_eq!(clean_text("  Lisbon  ").as_deref(), Some("Lisbon"));
        assert!(clean_text("   ").is_none());
        assert!(clean_text(&"x".repeat(MAX_TEXT_CHARS + 1)).is_none());
        assert!(clean_text("bad\u{0007}text").is_none());
    }
}
