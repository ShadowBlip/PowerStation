use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use crate::performance::gpu::{
    acpi::platform_profile::set_platform_profile,
    platform::hardware::Hardware,
    tdp::{HardwareAccess, TDPDevice, TDPError, TDPResult},
};

/// Implementation of TDP control for Intel GPUs
pub struct Tdp {
    //pub path: String,
    hardware: Option<Hardware>,
    base_path: Option<PathBuf>,
}

impl HardwareAccess for Tdp {
    fn hardware(&self) -> Option<&Hardware> {
        self.hardware.as_ref()
    }
}

impl Tdp {
    pub fn new(_path: String) -> Tdp {
        let hardware = match Hardware::new() {
            Some(hardware) => {
                log::info!("Found Hardware interface for TDP control");
                Some(hardware)
            }
            None => None,
        };

        // Discover the package domain path. Prefer the MMIO interface when it
        // is available, matching Intel thermald's behavior. Some platforms
        // expose different limits through the MMIO and MSR interfaces.
        let mut base_path = None;
        for rapl_path in [
            "/sys/class/powercap/intel-rapl-mmio",
            "/sys/class/powercap/intel-rapl",
        ] {
            let Ok(mut rapl_dir) = fs::read_dir(rapl_path) else {
                continue;
            };
            while let Some(Ok(entry)) = rapl_dir.next() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if !file_type.is_dir() {
                    continue;
                }
                let file_name = entry.file_name();
                let Some(file_name) = file_name.to_str() else {
                    continue;
                };
                if !file_name.starts_with("intel-rapl") {
                    continue;
                }
                let domain_path = entry.path();
                let name_path = domain_path.join("name");
                let Ok(name) = fs::read_to_string(name_path) else {
                    continue;
                };
                if !name.as_str().trim().starts_with("package") {
                    continue;
                }
                log::info!("Using Intel RAPL package domain: {:?}", domain_path);
                base_path = Some(domain_path);
                break;
            }
            if base_path.is_some() {
                break;
            }
        }

        Tdp {
            hardware,
            base_path,
        }
    }

    /// Selects the platform profile configured for the given TDP. Firmware that
    /// applies its own power limits for a profile does so before the profile
    /// write returns, so the TDP set afterwards takes effect.
    fn apply_platform_profile(&self, tdp: f64) {
        let Some(config) = self
            .hardware
            .as_ref()
            .and_then(|h| h.platform_profile.as_ref())
        else {
            return;
        };
        let Some(entry) = config.profiles.iter().find(|p| tdp <= p.max_tdp) else {
            return;
        };
        match set_platform_profile(&config.name, &entry.profile) {
            Ok(true) => log::info!(
                "Set platform profile {} to {} for TDP {tdp} W",
                config.name,
                entry.profile
            ),
            Ok(false) => (),
            Err(TDPError::FeatureUnsupported) => {
                log::debug!("Platform profile {} not found", config.name)
            }
            Err(e) => log::warn!("Failed to set platform profile {}: {e:?}", config.name),
        }
    }
}

impl TDPDevice for Tdp {
    async fn tdp(&self) -> TDPResult<f64> {
        let Some(base_path) = self.base_path.as_ref() else {
            return Err(TDPError::FeatureUnsupported);
        };
        let path = base_path.join("constraint_0_power_limit_uw");
        let result = fs::read_to_string(path);
        let content = result.map_err(|err| TDPError::IOError(err.to_string()))?;
        let content = content.trim();

        // Parse the output to get the long TDP
        let long_tdp = match content.parse::<f64>() {
            Ok(v) => v,
            Err(e) => {
                log::error!("{}", e);
                return Err(TDPError::FailedOperation(e.to_string()));
            }
        };

        Ok(long_tdp / 1000000.0)
    }

    async fn set_tdp(&mut self, value: f64) -> TDPResult<()> {
        let Some(base_path) = self.base_path.as_ref() else {
            return Err(TDPError::FeatureUnsupported);
        };
        if value < 1.0 {
            let err = "Cowardly refusing to set TDP less than 1";
            log::warn!("{}", err);
            return Err(TDPError::InvalidArgument(String::from(err)));
        }
        self.apply_platform_profile(value);

        // Get the current boost value so the peak tdp can be set *boost*
        // distance away.
        let mut boost = self.boost().await?;
        if boost < 0.0 {
            log::warn!("Boost is less than 0, setting to 0");
            boost = 0.0;
        }

        // Open the sysfs file to write to
        let path = base_path.join("constraint_0_power_limit_uw");
        let file = OpenOptions::new().write(true).open(path);

        // Convert the value to a writable string
        let value = format!("{}", value * 1000000.0);

        // Write the value
        file.map_err(|err| TDPError::FailedOperation(err.to_string()))?
            .write_all(value.as_bytes())
            .map_err(|err| TDPError::IOError(err.to_string()))?;

        // Update the boost value
        self.set_boost(boost).await
    }

    async fn boost(&self) -> TDPResult<f64> {
        let Some(base_path) = self.base_path.as_ref() else {
            return Err(TDPError::FeatureUnsupported);
        };
        let path = base_path.join("constraint_1_power_limit_uw");
        let result = fs::read_to_string(path);
        let content = result.map_err(|err| TDPError::IOError(err.to_string()))?;
        let content = content.trim();

        // Parse the output to get the peak TDP
        let peak_tdp = match content.parse::<f64>() {
            Ok(v) => v,
            Err(e) => {
                log::error!("{}", e);
                return Err(TDPError::FailedOperation(e.to_string()));
            }
        };

        let tdp = self.tdp().await?;
        Ok((peak_tdp / 1000000.0) - tdp)
    }

    async fn set_boost(&mut self, value: f64) -> TDPResult<()> {
        let Some(base_path) = self.base_path.as_ref() else {
            return Err(TDPError::FeatureUnsupported);
        };
        log::debug!("Setting Boost: {}", value);
        if value < 0.0 {
            let err = "Cowardly refusing to set TDP Boost less than 0";
            log::warn!("{}", err);
            return Err(TDPError::InvalidArgument(String::from(err)));
        }

        let tdp = self.tdp().await?;
        let boost = value;
        let short_tdp = if boost > 0.0 {
            (boost + tdp) * 1000000.0
        } else {
            tdp * 1000000.0
        };

        // Write the short tdp
        let path = base_path.join("constraint_1_power_limit_uw");
        let file = OpenOptions::new().write(true).open(path);
        let value = format!("{}", short_tdp);
        file.map_err(|err| TDPError::FailedOperation(err.to_string()))?
            .write_all(value.as_bytes())
            .map_err(|err| TDPError::IOError(err.to_string()))
    }

    async fn thermal_throttle_limit_c(&self) -> TDPResult<f64> {
        log::error!("Thermal throttling not supported on intel gpu");
        Err(TDPError::FeatureUnsupported)
    }

    async fn set_thermal_throttle_limit_c(&mut self, _limit: f64) -> TDPResult<()> {
        log::error!("Thermal throttling not supported on intel gpu");
        Err(TDPError::FeatureUnsupported)
    }

    async fn power_profile(&self) -> TDPResult<String> {
        log::error!("Power profiles not supported on intel gpu");
        Err(TDPError::FeatureUnsupported)
    }

    async fn set_power_profile(&mut self, _profile: String) -> TDPResult<()> {
        log::error!("Power profiles not supported on intel gpu");
        Err(TDPError::FeatureUnsupported)
    }

    async fn power_profiles_available(&self) -> TDPResult<Vec<String>> {
        log::error!("Power profiles not supported on intel gpu");
        Err(TDPError::FeatureUnsupported)
    }
}
