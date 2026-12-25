use crate::performance::gpu::{
    acpi::firmware::Acpi,
    asus::asus_wmi::AsusWmi,
    platform::hardware::Hardware,
    tdp::{HardwareAccess, TDPDevice, TDPError, TDPResult},
};

use super::hwmon::Hwmon;
use super::ppt::PptControl;
#[cfg(target_arch = "x86_64")]
use super::ryzenadj::RyzenAdjTdp;

/// Implementation of TDP control for AMD GPUs
pub struct Tdp {
    selected: Option<Backend>,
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
    fn reset_targets(&mut self) {
        self.selected = None;
        if let Some(hwmon) = &mut self.hwmon {
            hwmon.targets.reset();
            if hwmon.targets.active() {
                self.selected = Some(Backend::Hwmon);
            }
        }
        #[cfg(target_arch = "x86_64")]
        if let Some(ryzenadj) = &mut self.ryzenadj {
            ryzenadj.targets.reset();
            if ryzenadj.targets.active() {
                self.selected = Some(Backend::RyzenAdj);
            }
        }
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
        let ryzenadj = match RyzenAdjTdp::new(device_id.to_string()) {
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
            selected: None,
            asus_wmi,
            acpi,
            #[cfg(target_arch = "x86_64")]
            ryzenadj,
            hwmon,
            hardware,
        }
    }
}

#[derive(Clone, Copy)]
enum Limit {
    Tdp,
    Boost,
}

#[derive(Clone, Copy, PartialEq)]
enum Backend {
    Hwmon,
    #[cfg(target_arch = "x86_64")]
    RyzenAdj,
}

impl Tdp {
    async fn read_limit(&self, limit: Limit) -> TDPResult<f64> {
        if !self.pins_limits() {
            if let Some(wmi) = &self.asus_wmi {
                let result = match limit {
                    Limit::Tdp => wmi.tdp().await,
                    Limit::Boost => wmi.boost().await,
                };
                match result {
                    Ok(value) => return Ok(value),
                    Err(err) => log::warn!("Failed to read power limit using ASUS WMI: {err:?}"),
                }
            }
        }
        if let Some(hwmon) = self.hwmon.as_ref().filter(|_| self.uses_hwmon()) {
            let result = match limit {
                Limit::Tdp => hwmon.tdp().await,
                Limit::Boost => hwmon.boost().await,
            };
            match result {
                Err(TDPError::FeatureUnsupported) if self.selected.is_none() => {}
                result => return result,
            }
        }
        #[cfg(target_arch = "x86_64")]
        if let Some(dev) = &self.ryzenadj {
            return match limit {
                Limit::Tdp => dev.tdp().await,
                Limit::Boost => dev.boost().await,
            };
        }
        Err(TDPError::FeatureUnsupported)
    }

    fn uses_hwmon(&self) -> bool {
        matches!(self.selected, None | Some(Backend::Hwmon))
    }

    async fn write_limit(&mut self, limit: Limit, value: f64) -> TDPResult<()> {
        if !self.pins_limits() {
            if let Some(wmi) = &mut self.asus_wmi {
                let written = match limit {
                    Limit::Tdp => wmi.try_set_tdp(value).await?,
                    Limit::Boost => wmi.try_set_boost(value).await?,
                };
                if written {
                    return Ok(());
                }
            }
        }

        // Once an alternative writes, don't read a stale ASUS SPL or retry a
        // failed write through a device with a different definition of boost.
        let use_hwmon = self.uses_hwmon();
        if let Some(dev) = self.hwmon.as_mut().filter(|_| use_hwmon) {
            let result = match limit {
                Limit::Tdp => dev.set_tdp(value).await,
                // Some GPUs expose slow PPT but have no fast PPT control.
                Limit::Boost if self.selected.is_none() => match dev.read_cap("fastPPT") {
                    Ok(_) => dev.set_boost(value).await,
                    Err(err) => Err(err),
                },
                Limit::Boost => dev.set_boost(value).await,
            };
            if dev.pins_limits() || (self.asus_wmi.is_some() && result.is_ok()) {
                self.selected = Some(Backend::Hwmon);
            }
            match result {
                Err(TDPError::FeatureUnsupported) if self.selected.is_none() => {}
                result => return result,
            }
        }
        #[cfg(target_arch = "x86_64")]
        if let Some(dev) = &mut self.ryzenadj {
            let result = match limit {
                Limit::Tdp => dev.set_tdp(value).await,
                Limit::Boost => dev.set_boost(value).await,
            };
            if dev.pins_limits() || (self.asus_wmi.is_some() && result.is_ok()) {
                self.selected = Some(Backend::RyzenAdj);
            }
            return result;
        }
        Err(TDPError::FeatureUnsupported)
    }
}

impl TDPDevice for Tdp {
    fn pins_limits(&self) -> bool {
        self.selected.is_some()
    }

    async fn tdp(&self) -> TDPResult<f64> {
        self.read_limit(Limit::Tdp).await
    }
    async fn set_tdp(&mut self, value: f64) -> TDPResult<()> {
        self.write_limit(Limit::Tdp, value).await
    }
    async fn boost(&self) -> TDPResult<f64> {
        self.read_limit(Limit::Boost).await
    }
    async fn set_boost(&mut self, value: f64) -> TDPResult<()> {
        self.write_limit(Limit::Boost, value).await
    }

    async fn thermal_throttle_limit_c(&self) -> TDPResult<f64> {
        log::info!("Get tctl limit");
        #[cfg(target_arch = "x86_64")]
        if self.ryzenadj.is_some() {
            let ryzenadj = self.ryzenadj.as_ref().unwrap();
            match ryzenadj.thermal_throttle_limit_c() {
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
            match ryzenadj.set_thermal_throttle_limit_c(limit) {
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
        if let Some(ryzenadj) = &self.ryzenadj {
            // RyzenAdj has no profile readback. The display default isn't a confirmed selection.
            return Ok(ryzenadj
                .profile
                .as_deref()
                .unwrap_or("power-saving")
                .to_owned());
        }

        Err(TDPError::FailedOperation(
            "No TDP Interface available to read power profile.".into(),
        ))
    }

    async fn set_power_profile(&mut self, profile: String) -> TDPResult<()> {
        log::info!("Set power_profile");
        if self.acpi.is_some() {
            let acpi = self.acpi.as_mut().unwrap();
            let result = acpi.set_power_profile(profile.clone()).await;
            match result {
                Ok(_) => {
                    if matches!(result, Ok(true)) {
                        #[cfg(target_arch = "x86_64")]
                        if let Some(dev) = &mut self.ryzenadj {
                            dev.profile = None;
                        }
                        self.reset_targets();
                    }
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
            match ryzenadj.set_power_profile(profile.clone()) {
                Ok(changed) => {
                    if changed {
                        self.reset_targets();
                    }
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
            return Ok(vec![
                "max-performance".to_string(),
                "power-saving".to_string(),
            ]);
        }

        Err(TDPError::FailedOperation(
            "No TDP Interface available to list available power profiles.".into(),
        ))
    }
}
