use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct Config {
    pub models: Vec<ModelConfig>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct ModelConfig {
    pub model_name: String,
    pub min_tdp: f64,
    pub max_tdp: f64,
    pub max_boost: f64,
    pub platform_profile: Option<PlatformProfileConfig>,
}

/// Platform profile to select from the requested TDP, for firmware whose
/// performance modes (and their fan curves) are separate from the TDP.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct PlatformProfileConfig {
    /// Name of the device in /sys/class/platform-profile
    pub name: String,
    /// Profiles in ascending order of their highest TDP
    pub profiles: Vec<TdpProfile>,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct TdpProfile {
    pub max_tdp: f64,
    pub profile: String,
}
