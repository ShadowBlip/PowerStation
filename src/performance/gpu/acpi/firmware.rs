use crate::performance::gpu::{
    acpi::platform_profile::{common_choices, common_profile, is_available, set_common_profile},
    tdp::{TDPError, TDPResult},
};

/// Implementation of acpi sysfs
pub struct Acpi {}

impl Acpi {
    /// Check if ACPI supports platform profiles on this device
    pub async fn new() -> Option<Self> {
        if !is_available() {
            return None;
        }
        Some(Self {})
    }

    /// Reads the currently set power profile
    pub async fn power_profile(&self) -> TDPResult<String> {
        let profile = common_profile()?;
        log::info!("Platform profile is currently set to {profile}");
        Ok(profile)
    }

    /// Returns a list of valid power profiles for this interface
    pub async fn power_profiles_available(&self) -> TDPResult<Vec<String>> {
        let profiles = common_choices()?;
        log::info!("Available platform profiles: {profiles:?}");
        Ok(profiles)
    }

    /// Sets the power profile to the given value
    pub async fn set_power_profile(&mut self, profile: String) -> TDPResult<()> {
        // Get the current profile so we can check if it needs to be set.
        let current = self.power_profile().await?;
        if current == profile {
            return Ok(());
        }

        let valid_profiles = self.power_profiles_available().await?;
        //TODO: This supports a legacy interface from when only RyzenAdj was supported. Once
        //OpenGamepadUI is updated to use the new power_profiles_available methods, switch to
        //only returning and error here.
        if !valid_profiles.contains(&profile) {
            log::warn!("Incompatible profile requested: {profile}. Attempting to translate to valid profile.");
            let translated = match profile.as_str() {
                "max-performance" => "performance",
                "power-saving" => "balanced",
                _ => {
                    return Err(TDPError::InvalidArgument(format!(
                        "{profile} is not a valid profile for Asus WMI."
                    )))
                }
            };
            set_common_profile(translated)?;
            log::info!("Set platform perfomance profile to {translated}");
            return Ok(());
        };

        set_common_profile(&profile)?;
        log::info!("Set platform perfomance profile to {profile}");
        Ok(())
    }
}
