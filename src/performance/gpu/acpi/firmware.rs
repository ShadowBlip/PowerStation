use crate::performance::gpu::tdp::{TDPError, TDPResult};

use std::fs;

const PLATFORM_PROFILE_PATH: &str = "/sys/firmware/acpi/platform_profile";
const PLATFORM_PROFILES_AVAIAL_PATH: &str = "/sys/firmware/acpi/platform_profile_choices";

/// Implementation of acpi sysfs
pub struct Acpi {}

impl Acpi {
    /// Check if ACPI supports platform profiles on this device
    pub async fn new() -> Option<Self> {
        if fs::metadata(PLATFORM_PROFILE_PATH).is_err()
            || fs::metadata(PLATFORM_PROFILES_AVAIAL_PATH).is_err()
        {
            return None;
        }
        Some(Self {})
    }

    /// Reads the currently set power profile
    pub async fn power_profile(&self) -> TDPResult<String> {
        match fs::read(PLATFORM_PROFILE_PATH) {
            Ok(data) => {
                let profile = match String::from_utf8(data) {
                    Ok(profile) => profile.split_whitespace().collect(),
                    Err(e) => {
                        return Err(TDPError::IOError(format!(
                            "Failed to convert utf8 data  to string: {e:?}"
                        )))
                    }
                };

                log::info!("Platform profile is currently set to {profile}");
                Ok(profile)
            }
            Err(e) => Err(TDPError::IOError(format!(
                "Failed to read platform profile: {e:?}"
            ))),
        }
    }

    /// Returns a list of valid power profiles for this interface
    pub async fn power_profiles_available(&self) -> TDPResult<Vec<String>> {
        match fs::read(PLATFORM_PROFILES_AVAIAL_PATH) {
            Ok(data) => {
                let profiles_raw = match String::from_utf8(data) {
                    Ok(profile) => profile,
                    Err(e) => {
                        return Err(TDPError::IOError(format!(
                            "Failed to convert utf8 data  to string: {e:?}"
                        )))
                    }
                };
                let mut profiles = Vec::new();
                for profile in profiles_raw.split_whitespace() {
                    profiles.push(profile.to_string());
                }

                log::info!("Available platform profiles: {profiles:?}");
                Ok(profiles)
            }
            Err(e) => Err(TDPError::IOError(format!(
                "Failed to read platform profile: {e:?}"
            ))),
        }
    }

    /// Returns whether a profile was written.
    pub async fn set_power_profile(&mut self, profile: String) -> TDPResult<bool> {
        let current = self.power_profile().await?;
        if current == profile {
            return Ok(false);
        }
        let valid_profiles = self.power_profiles_available().await?;
        let target = if valid_profiles.contains(&profile) {
            profile.as_str()
        } else {
            // Older OpenGamepadUI clients send RyzenAdj profile names.
            match profile.as_str() {
                "max-performance" => "performance",
                "power-saving" => "balanced",
                _ => {
                    return Err(TDPError::InvalidArgument(format!(
                        "Invalid ACPI profile: {profile}"
                    )))
                }
            }
        };
        if current == target {
            return Ok(false);
        }
        fs::write(PLATFORM_PROFILE_PATH, target)?;
        Ok(true)
    }
}
