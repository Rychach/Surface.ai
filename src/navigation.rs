use std::{fmt, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationApp {
    Waze,
    GoogleMaps,
    AppleMaps,
    Coyote,
}

impl FromStr for NavigationApp {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "waze" => Ok(Self::Waze),
            "google" | "google-maps" | "maps" => Ok(Self::GoogleMaps),
            "apple" | "apple-maps" => Ok(Self::AppleMaps),
            "coyote" => Ok(Self::Coyote),
            _ => Err(format!("unsupported navigation app: {value}")),
        }
    }
}

impl fmt::Display for NavigationApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Waze => "Waze",
            Self::GoogleMaps => "Google Maps",
            Self::AppleMaps => "Apple Maps",
            Self::Coyote => "Coyote",
        })
    }
}

/// Build a destination URL for a supported navigation application.
/// The selected app remains responsible for route calculation and live turns.
pub fn route_url(app: NavigationApp, destination: &str) -> String {
    let destination = urlencoding::encode(destination.trim());
    match app {
        NavigationApp::Waze => {
            format!("https://waze.com/ul?q={destination}&navigate=yes")
        }
        NavigationApp::GoogleMaps => {
            format!("https://www.google.com/maps/dir/?api=1&destination={destination}&travelmode=driving")
        }
        NavigationApp::AppleMaps => {
            format!("https://maps.apple.com/?address={destination}&dirflg=d")
        }
        NavigationApp::Coyote => {
            // Coyote's public URL/deep-link behavior varies by platform and region.
            // This web route keeps the destination portable without inventing a proprietary API.
            format!("https://www.google.com/maps/search/?api=1&query={destination}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_generate_encoded_urls() {
        let url = route_url(NavigationApp::Waze, "Main Street, Paris");
        assert!(url.contains("Main%20Street%2C%20Paris"));
    }

    #[test]
    fn provider_names_are_case_insensitive() {
        assert_eq!("APPLE-MAPS".parse(), Ok(NavigationApp::AppleMaps));
    }
}
