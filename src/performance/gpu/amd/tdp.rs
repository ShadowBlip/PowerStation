use crate::performance::gpu::{
    acpi::firmware::Acpi,
    asus::asus_wmi::AsusWmi,
    platform::hardware::Hardware,
    tdp::{HardwareAccess, TDPDevice, TDPError, TDPResult},
};

use super::hwmon::Hwmon;
#[cfg(target_arch = "x86_64")]
use super::ryzenadj::RyzenAdjTdp;

/// Implementation of TDP control for AMD GPUs
pub struct Tdp {
    asus_wmi: Option<AsusWmi>,
    acpi: Option<Acpi>,
    #[cfg(target_arch = "x86_64")]
    ryzenadj: Option<RyzenAdjTdp>,
    hwmon: Option<Hwmon>,
    hardware: Option<Hardware>,
}

// Implement HardwareAccess for Tdp
impl HardwareAccess for Tdp {
    fn hardware(&self) -> Option<&Hardware> {
        self.hardware.as_ref()
    }
}

impl Tdp {
    pub fn set_tdp_and_boost(&mut self, tdp: f64, boost: f64) -> TDPResult<()> {
        if self.asus_wmi.is_some() {
            return Err(TDPError::FeatureUnsupported);
        }
        let bounds = self
            .hardware
            .as_ref()
            .ok_or_else(|| TDPError::FailedOperation("No hardware limits available".into()))?;
        if !tdp.is_finite() || tdp < 1.0 || !(bounds.min_tdp..=bounds.max_tdp).contains(&tdp) {
            return Err(TDPError::InvalidArgument(format!(
                "TDP {tdp} W outside device range {}–{} W",
                bounds.min_tdp, bounds.max_tdp
            )));
        }
        if !boost.is_finite() || !(0.0..=bounds.max_boost).contains(&boost) {
            return Err(TDPError::InvalidArgument(format!(
                "Boost {boost} W outside device range 0–{} W",
                bounds.max_boost
            )));
        }

        // Select before writing. A backend error may leave some limits applied.
        if let Some(hwmon) = &mut self.hwmon {
            if hwmon.has_ppt_caps()? {
                return hwmon.set_tdp_and_boost(tdp, boost);
            }
        }
        #[cfg(target_arch = "x86_64")]
        if let Some(ryzenadj) = &mut self.ryzenadj {
            return ryzenadj.set_tdp_and_boost(tdp, boost);
        }
        Err(TDPError::FeatureUnsupported)
    }

    pub async fn new(path: &str, device_id: &str) -> Tdp {
        let asus_wmi = match AsusWmi::new().await {
            Some(asus_wmi) => {
                log::info!("Found Asus WMI interface for TDP control");
                Some(asus_wmi)
            }
            None => None,
        };

        let acpi = match Acpi::new().await {
            Some(acpi) => {
                log::info!("Found ACPI interface for platform profile control");
                Some(acpi)
            }
            None => None,
        };

        let hwmon = match Hwmon::new(path) {
            Ok(hwmon) => {
                log::info!("Found hwmon interface for TDP control");
                Some(hwmon)
            }
            Err(e) => {
                log::debug!("Unable to find hwmon interface: {e}");
                None
            }
        };

        #[cfg(target_arch = "x86_64")]
        let ryzenadj = match RyzenAdjTdp::new(path.to_string(), device_id.to_string()) {
            Ok(ryzenadj) => {
                log::info!("Found RyzenAdj interface for TDP control");
                Some(ryzenadj)
            }
            Err(e) => {
                log::warn!("Failed to create Ryzenadj Instance: {e:?}");
                None
            }
        };

        let hardware = match Hardware::new() {
            Some(hardware) => {
                log::info!("Found Hardware interface for TDP control");
                Some(hardware)
            }
            None => {
                if let Some(hwmon) = hwmon.as_ref() {
                    log::info!("Found Hardware interface from hwmon for TDP control");
                    hwmon.hardware().cloned()
                } else {
                    None
                }
            }
        };

        Tdp {
            asus_wmi,
            acpi,
            #[cfg(target_arch = "x86_64")]
            ryzenadj,
            hwmon,
            hardware,
        }
    }
}

impl TDPDevice for Tdp {
    async fn tdp(&self) -> TDPResult<f64> {
        log::info!("Get TDP");

        // TODO: set platform profile based on % of max TDP.
        if self.asus_wmi.is_some() {
            let asus_wmi = self.asus_wmi.as_ref().unwrap();
            match asus_wmi.tdp().await {
                Ok(tdp) => {
                    log::info!("TDP is currently {tdp}");
                    return Ok(tdp);
                }
                Err(e) => {
                    log::warn!("Failed to read current TDP using Asus WMI: {e:?}");
                }
            };
        };

        // TODO: set platform profile based on % of max TDP.
        if let Some(hwmon) = self.hwmon.as_ref() {
            match hwmon.tdp().await {
                Ok(tdp) => {
                    log::info!("TDP is currently {tdp}");
                    return Ok(tdp);
                }
                Err(e) => {
                    log::warn!("Failed to read current TDP using hwmon: {e:?}");
                }
            };
        }

        // TODO: set platform profile based on % of max TDP.
        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_ref().unwrap();
            match ryzenadj.tdp().await {
                Ok(tdp) => {
                    log::info!("TDP is currently {tdp}");
                    return Ok(tdp);
                }
                Err(e) => {
                    log::warn!("Failed to read current TDP using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to read TDP.".into(),
        ))
    }

    async fn set_tdp(&mut self, value: f64) -> TDPResult<()> {
        log::info!("Set TDP");
        if self.asus_wmi.is_some() {
            let asus_wmi = self.asus_wmi.as_mut().unwrap();
            match asus_wmi.set_tdp(value).await {
                Ok(_) => {
                    log::info!("TDP set to {value}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set TDP using Asus WMI: {e:?}");
                }
            };
        };

        if let Some(hwmon) = self.hwmon.as_mut() {
            match hwmon.set_tdp(value).await {
                Ok(tdp) => {
                    log::info!("TDP set to {value}");
                    return Ok(tdp);
                }
                Err(e) => {
                    log::warn!("Failed to set TDP using hwmon: {e:?}");
                }
            };
        }

        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_mut().unwrap();
            match ryzenadj.set_tdp(value).await {
                Ok(_) => {
                    log::info!("TDP set to {value}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set TDP using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to set TDP.".into(),
        ))
    }

    async fn boost(&self) -> TDPResult<f64> {
        log::info!("Get TDP Boost");
        if self.asus_wmi.is_some() {
            let asus_wmi = self.asus_wmi.as_ref().unwrap();
            match asus_wmi.boost().await {
                Ok(boost) => {
                    log::info!("Boost is currently {boost}");
                    return Ok(boost);
                }
                Err(e) => {
                    log::warn!("Failed to read current boost using Asus WMI: {e:?}");
                }
            };
        };

        if let Some(hwmon) = self.hwmon.as_ref() {
            match hwmon.boost().await {
                Ok(boost) => {
                    log::info!("Boost is currently {boost}");
                    return Ok(boost);
                }
                Err(e) => {
                    log::warn!("Failed to read current boost using hwmon: {e:?}");
                }
            };
        };

        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_ref().unwrap();
            match ryzenadj.boost().await {
                Ok(boost) => {
                    log::info!("Boost is currently {boost}");
                    return Ok(boost);
                }
                Err(e) => {
                    log::warn!("Failed to read current boost using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to read boost.".into(),
        ))
    }

    async fn set_boost(&mut self, value: f64) -> TDPResult<()> {
        log::info!("Set TDP Boost");
        if self.asus_wmi.is_some() {
            let asus_wmi = self.asus_wmi.as_mut().unwrap();
            match asus_wmi.set_boost(value).await {
                Ok(_) => {
                    log::info!("Boost set to {value}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set boost using Asus WMI: {e:?}");
                }
            };
        };

        if let Some(hwmon) = self.hwmon.as_mut() {
            match hwmon.set_boost(value).await {
                Ok(_) => {
                    log::info!("Boost set to {value}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set boost using hwmon: {e:?}");
                }
            };
        };

        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_mut().unwrap();
            match ryzenadj.set_boost(value).await {
                Ok(_) => {
                    log::info!("Boost set to {value}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set boost using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to set boost.".into(),
        ))
    }

    async fn thermal_throttle_limit_c(&self) -> TDPResult<f64> {
        log::info!("Get tctl limit");
        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_ref().unwrap();
            match ryzenadj.thermal_throttle_limit_c().await {
                Ok(limit) => {
                    log::info!("Thermal throttle limit is currently {limit}");
                    return Ok(limit);
                }
                Err(e) => {
                    log::warn!("Failed to read thermal trottle limit using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to read thermal throttle limit.".into(),
        ))
    }

    async fn set_thermal_throttle_limit_c(&mut self, limit: f64) -> TDPResult<()> {
        log::info!("Set tctl limit");
        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_mut().unwrap();
            match ryzenadj.set_thermal_throttle_limit_c(limit).await {
                Ok(_) => {
                    log::info!("Thermal throttle limit was set to {:e}", limit as i32);
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set thermal trottle limit using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to set thermal throttle limit.".into(),
        ))
    }

    async fn power_profile(&self) -> TDPResult<String> {
        log::info!("Get power_profile");
        if self.acpi.is_some() {
            let acpi = self.acpi.as_ref().unwrap();
            match acpi.power_profile().await {
                Ok(profile) => {
                    log::info!("Power profile is currently {profile}");
                    return Ok(profile);
                }
                Err(e) => {
                    log::warn!("Failed to read power profile using ACPI: {e:?}");
                }
            };
        };

        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_ref().unwrap();
            match ryzenadj.power_profile().await {
                Ok(profile) => {
                    log::info!("Power profile is currently {profile}");
                    return Ok(profile);
                }
                Err(e) => {
                    log::warn!("Failed to read power profile using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to read power profile.".into(),
        ))
    }

    async fn set_power_profile(&mut self, profile: String) -> TDPResult<()> {
        log::info!("Set power_profile");
        if self.acpi.is_some() {
            let acpi = self.acpi.as_mut().unwrap();
            match acpi.set_power_profile(profile.clone()).await {
                Ok(_) => {
                    log::info!("Power profile was set to {profile}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set power profile using ACPI: {e:?}");
                }
            };
        };

        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_mut().unwrap();
            match ryzenadj.set_power_profile(profile.clone()).await {
                Ok(_) => {
                    log::info!("Power profile was set to {profile}");
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("Failed to set power profile using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to set power profile.".into(),
        ))
    }

    async fn power_profiles_available(&self) -> TDPResult<Vec<String>> {
        if self.acpi.is_some() {
            let acpi = self.acpi.as_ref().unwrap();
            match acpi.power_profiles_available().await {
                Ok(profiles) => {
                    log::info!("Available power profiles are {profiles:?}");
                    return Ok(profiles);
                }
                Err(e) => {
                    log::warn!("Failed to read available power profiles using ACPI: {e:?}");
                }
            };
        };

        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_ref().unwrap();
            match ryzenadj.power_profiles_available().await {
                Ok(profiles) => {
                    log::info!("Available power profiles are {profiles:?}");
                    return Ok(profiles);
                }
                Err(e) => {
                    log::warn!("Failed to read available power profiles using RyzenAdj: {e:?}");
                }
            };
        };

        Err(TDPError::FailedOperation(
            "No TDP Interface available to list available power profiles.".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_pairs_are_rejected_before_trying_a_backend() {
        let mut device = Tdp {
            asus_wmi: None,
            acpi: None,
            #[cfg(target_arch = "x86_64")]
            ryzenadj: None,
            hwmon: None,
            hardware: Some(Hardware {
                min_tdp: 10.0,
                max_tdp: 55.0,
                max_boost: 0.0,
            }),
        };
        for (tdp, boost) in [
            (9.0, 0.0),
            (56.0, 0.0),
            (f64::NAN, 0.0),
            (f64::INFINITY, 0.0),
            (30.0, f64::NAN),
            (30.0, -1.0),
            (30.0, 1.0),
        ] {
            assert!(matches!(
                device.set_tdp_and_boost(tdp, boost),
                Err(TDPError::InvalidArgument(_))
            ));
        }
        for tdp in [10.0, 55.0] {
            assert!(matches!(
                device.set_tdp_and_boost(tdp, 0.0),
                Err(TDPError::FeatureUnsupported)
            ));
        }
    }
}
