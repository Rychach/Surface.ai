use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SocialProvider {
    Instagram,
    FacebookGroups,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatus {
    pub provider: SocialProvider,
    pub connected: bool,
    pub authorization_required: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RideSearch {
    pub country: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub radius_km: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommunityRide {
    pub id: String,
    pub title: String,
    pub group_name: String,
    pub provider: SocialProvider,
    pub starts_at: String,
    pub latitude: f64,
    pub longitude: f64,
    pub country: String,
    pub public_group_url: String,
    pub attendee_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommunityResponse {
    pub search: RideSearch,
    pub providers: Vec<ProviderStatus>,
    pub rides: Vec<CommunityRide>,
    pub notice: String,
}

pub fn providers() -> Vec<ProviderStatus> {
    vec![
        ProviderStatus {
            provider: SocialProvider::Instagram,
            connected: false,
            authorization_required: true,
        },
        ProviderStatus {
            provider: SocialProvider::FacebookGroups,
            connected: false,
            authorization_required: true,
        },
    ]
}

pub fn search(search: RideSearch) -> CommunityResponse {
    CommunityResponse {
        search,
        providers: providers(),
        rides: Vec::new(),
        notice: "Connect an authorized provider to load public rides and groups. Cloud Surf does not scrape private content.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_requires_provider_data_before_showing_rides() {
        let result = search(RideSearch {
            country: "US".into(),
            latitude: None,
            longitude: None,
            radius_km: 50.0,
        });
        assert!(result.rides.is_empty());
        assert_eq!(result.providers.len(), 2);
    }
}
