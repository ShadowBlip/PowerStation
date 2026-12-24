#![cfg(target_arch = "x86_64")]
use std::error::Error;

use libryzenadj::RyzenAdj;

use super::ppt::{PptControl, Targets};

use crate::performance::gpu::{
    platform::hardware::Hardware,
    tdp::{HardwareAccess, TDPDevice, TDPError, TDPResult},
};

/// Steam Deck GPU ID
const DEV_ID_VANGOGH: &str = "163f";
const DEV_ID_SEPHIROTH: &str = "1435";

/// Implementation of TDP control for AMD GPUs
pub struct RyzenAdjTdp {
    //pub path: String,
    pub device_id: String,
    pub profile: String,
    ryzenadj: RyzenAdj,
    pub unsupported_stapm_limit: f32,
    pub unsupported_ppt_limit_fast: f32,
    pub unsupported_thm_limit: f32,
    targets: Targets,
    // We need Hardware for the TDPDevice trait's default methods
    hardware: Option<Hardware>,
}

impl HardwareAccess for RyzenAdjTdp {
    fn hardware(&self) -> Option<&Hardware> {
        self.hardware.as_ref()
    }
}

unsafe impl Sync for RyzenAdjTdp {} // implementor (RyzenAdj) may be unsafe
unsafe impl Send for RyzenAdjTdp {} // implementor (RyzenAdj) may be unsafe

impl RyzenAdjTdp {
    /// Create a new TDP instance
    pub fn new(_path: String, device_id: String) -> Result<RyzenAdjTdp, Box<dyn Error>> {
        // Currently there is no known way to read this value
        let profile = String::from("power-saving");

        // Set fake TDP limits for GPUs that don't support ryzenadj monitoring (e.g. Steam Deck)
        let unsupported_stapm_limit: f32 = match device_id.as_str() {
            DEV_ID_VANGOGH => 12.0,
            DEV_ID_SEPHIROTH => 12.0,
            _ => 10.0,
        };
        let unsupported_ppt_limit_fast: f32 = match device_id.as_str() {
            DEV_ID_VANGOGH => 15.0,
            DEV_ID_SEPHIROTH => 15.0,
            _ => 10.0,
        };
        let unsupported_thm_limit: f32 = match device_id.as_str() {
            DEV_ID_VANGOGH => 95.0,
            DEV_ID_SEPHIROTH => 95.0,
            _ => 95.0,
        };
        let ryzenadj = RyzenAdj::new().map_err(|err| err.to_string())?;

        // Get hardware instance for min/max TDP values
        let hardware = match Hardware::new() {
            Some(hardware) => {
                log::info!("Found Hardware interface for RyzenAdj TDP control");
                Some(hardware)
            }
            None => None,
        };

        Ok(RyzenAdjTdp {
            //path,
            device_id,
            profile,
            ryzenadj,
            unsupported_stapm_limit,
            unsupported_ppt_limit_fast,
            unsupported_thm_limit,
            targets: Targets::default(),
            hardware,
        })
    }

    /// Returns true if ryzenadj cannot read values from the given GPU
    fn is_unsupported_gpu(&self) -> bool {
        matches!(self.device_id.as_str(), DEV_ID_VANGOGH | DEV_ID_SEPHIROTH)
    }

    /// Set the current Slow PPT limit using ryzenadj
    fn set_ppt_limit_slow(&mut self, value: u32) -> Result<(), String> {
        log::debug!("Setting slow ppt limit to {}", value);
        match self.ryzenadj.set_slow_limit(value) {
            Ok(x) => Ok(x),
            Err(e) => {
                let err = format!("Failed to set slow ppt limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    // Get the PPT slow limit
    fn get_ppt_limit_slow(&self) -> Result<f32, String> {
        log::debug!("Getting ppt slow limit");

        match self.ryzenadj.get_slow_limit() {
            Ok(x) => Ok(x),
            Err(e) => {
                let err = format!("Failed to get ppt slow limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    /// Set the current Fast PPT limit using ryzenadj
    fn set_ppt_limit_fast(&mut self, value: u32) -> Result<(), String> {
        log::debug!("Setting fast ppt limit to {}", value);
        match self.ryzenadj.set_fast_limit(value) {
            Ok(x) => {
                // Save the new value for APU's that can't read this attribute.
                if self.is_unsupported_gpu() {
                    self.unsupported_ppt_limit_fast = value as f32;
                }
                Ok(x)
            }
            Err(e) => {
                let err = format!("Failed to set fast ppt limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    /// Get the PPT fast limit
    fn _get_ppt_limit_fast(&self) -> Result<f32, String> {
        log::debug!("Getting ppt fast limit");

        // Return what we last set the value to for APU's that can't read this
        // attribute.
        if self.is_unsupported_gpu() {
            return Ok(self.unsupported_ppt_limit_fast);
        }

        if let Err(e) = self.ryzenadj.refresh() {
            log::error!("Failed to refresh ryzenadj: {}", e);
        }

        // Get the fast limit from ryzenadj
        match self.ryzenadj.get_fast_limit() {
            Ok(x) => {
                log::debug!("Got fast limit: {}", x);
                Ok(x)
            }
            Err(e) => {
                let err = format!("Failed to get ppt fast limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    /// Set the current TDP value using ryzenadj
    fn set_stapm_limit(&mut self, value: u32) -> Result<(), String> {
        log::debug!("Setting stapm limit to {}", value);
        match self.ryzenadj.set_stapm_limit(value) {
            Ok(x) => {
                log::debug!("Set stapm limit to {}", value);
                // Save the new value for APU's that can't read this attribute.
                if self.is_unsupported_gpu() {
                    self.unsupported_stapm_limit = value as f32 / 1000.0;
                }
                Ok(x)
            }
            Err(e) => {
                let err = format!("Failed to set stapm limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    /// Returns the current TDP value using ryzenadj
    fn get_stapm_limit(&self) -> Result<f32, String> {
        log::debug!("Getting stapm limit");

        // Return what we last set the value to for APU's that can't read this
        // attribute.
        if self.is_unsupported_gpu() {
            return Ok(self.unsupported_stapm_limit);
        }

        self.ryzenadj.refresh().map_err(|e| e.to_string())?;
        match self.ryzenadj.get_stapm_limit() {
            Ok(x) => {
                log::debug!("Got stapm limit: {}", x);
                Ok(x)
            }
            Err(e) => {
                let err = format!("Failed to get stapm limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    // Sets the thermal limit value using ryzenadj
    fn set_thm_limit(&mut self, value: u32) -> Result<(), String> {
        log::debug!("Setting thm limit to: {}", value);
        match self.ryzenadj.set_tctl_temp(value) {
            Ok(x) => {
                // Save the new value for APU's that can't read this attribute.
                if self.is_unsupported_gpu() {
                    self.unsupported_thm_limit = value as f32;
                }
                Ok(x)
            }

            Err(e) => {
                let err = format!("Failed to set tctl limit: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    /// Returns the current thermal limit value using ryzenadj
    fn get_thm_limit(&self) -> Result<f32, String> {
        log::debug!("Getting thm limit");

        // Return what we last set the value to for APU's that can't read this
        // attribute.
        if self.is_unsupported_gpu() {
            return Ok(self.unsupported_thm_limit);
        }

        if let Err(e) = self.ryzenadj.refresh() {
            log::error!("Failed to refresh ryzenadj: {}", e);
        }

        // Get the value from ryzenadj
        match self.ryzenadj.get_tctl_temp() {
            Ok(x) => Ok(x),
            Err(e) => {
                let err = format!("Failed to get tctl temp: {}", e);
                log::error!("{}", err);
                Err(err)
            }
        }
    }

    /// Set the power profile to the given profile
    fn set_power_profile(&self, profile: String) -> Result<(), String> {
        log::debug!("Setting power profile");
        match profile.as_str() {
            "power-saving" => self
                .ryzenadj
                .set_power_saving()
                .map_err(|err| err.to_string()),
            "max-performance" => self
                .ryzenadj
                .set_max_performance()
                .map_err(|err| err.to_string()),
            _ => Err(String::from(
                "Invalid power profile. Must be in [max-performance, power-saving]",
            )),
        }
    }
}

impl PptControl for RyzenAdjTdp {
    fn targets(&mut self) -> &mut Targets {
        &mut self.targets
    }

    fn read_tdp(&self) -> TDPResult<f64> {
        Ok(self.get_stapm_limit().map_err(TDPError::FailedOperation)? as f64)
    }

    fn read_boost(&self) -> TDPResult<f64> {
        // Use one SMU snapshot for both readings. A second refresh between
        // them can turn a change in TDP into an apparent change in boost.
        let tdp = self.read_tdp()?;
        if !tdp.is_finite() || tdp < 1.0 {
            return Err(TDPError::FailedOperation(format!(
                "Invalid STAPM readback: {tdp} W"
            )));
        }
        if self.is_unsupported_gpu() {
            self.ryzenadj
                .refresh()
                .map_err(|e| TDPError::FailedOperation(e.to_string()))?;
        }
        let slow = self
            .get_ppt_limit_slow()
            .map_err(TDPError::FailedOperation)? as f64;
        Ok((slow - tdp).max(0.0))
    }

    fn write_base(&mut self, tdp: f64) -> TDPResult<()> {
        self.set_stapm_limit((tdp * 1000.0) as u32)
            .map_err(TDPError::FailedOperation)
    }

    fn write_burst(&mut self, tdp: f64, boost: f64) -> TDPResult<()> {
        let (slow, fast) = ppt_limits(tdp, boost);
        self.set_ppt_limit_slow(slow)
            .map_err(TDPError::FailedOperation)?;
        self.set_ppt_limit_fast(fast)
            .map_err(TDPError::FailedOperation)
    }
}

impl TDPDevice for RyzenAdjTdp {
    async fn tdp(&self) -> TDPResult<f64> {
        self.read_tdp()
    }

    async fn set_tdp(&mut self, value: f64) -> TDPResult<()> {
        self.change_tdp(value)
    }

    async fn boost(&self) -> TDPResult<f64> {
        self.read_boost()
    }

    async fn set_boost(&mut self, value: f64) -> TDPResult<()> {
        self.change_boost(value)
    }

    async fn thermal_throttle_limit_c(&self) -> TDPResult<f64> {
        let limit = RyzenAdjTdp::get_thm_limit(self)
            .map_err(|err| TDPError::FailedOperation(err.to_string()))?;
        Ok(limit.into())
    }

    async fn set_thermal_throttle_limit_c(&mut self, limit: f64) -> TDPResult<()> {
        log::debug!("Setting thermal throttle limit to: {}", limit);
        let limit = limit as u32;
        RyzenAdjTdp::set_thm_limit(self, limit)
            .map_err(|err| TDPError::FailedOperation(err.to_string()))
    }

    async fn power_profile(&self) -> TDPResult<String> {
        Ok(self.profile.clone())
    }

    async fn set_power_profile(&mut self, profile: String) -> TDPResult<()> {
        log::debug!("Setting power profile to: {}", profile);
        RyzenAdjTdp::set_power_profile(self, profile.clone())
            .map_err(|err| TDPError::FailedOperation(err.to_string()))?;
        self.profile = profile;
        Ok(())
    }

    async fn power_profiles_available(&self) -> TDPResult<Vec<String>> {
        Ok(vec![
            "max-performance".to_string(),
            "power-saving".to_string(),
        ])
    }
}

fn ppt_limits(stapm_limit_watts: f64, boost_watts: f64) -> (u32, u32) {
    let boosted_limit_watts = stapm_limit_watts + boost_watts;
    let slow_ppt_limit = (boosted_limit_watts * 1000.0) as u32;

    // With no boost allowance, fast PPT must not exceed the requested TDP.
    // This also matches RyzenAdj-based controllers that apply a strict limit
    // by writing the same value to STAPM, slow PPT, and fast PPT.
    let fast_ppt_limit = if boost_watts == 0.0 {
        slow_ppt_limit
    } else {
        (boosted_limit_watts * 1250.0) as u32
    };

    (slow_ppt_limit, fast_ppt_limit)
}

#[cfg(test)]
mod tests {
    use super::ppt_limits;

    #[test]
    fn zero_boost_keeps_slow_and_fast_ppt_at_tdp() {
        assert_eq!(ppt_limits(15.0, 0.0), (15_000, 15_000));
    }

    #[test]
    fn positive_boost_preserves_existing_ppt_behavior() {
        assert_eq!(ppt_limits(15.0, 5.0), (20_000, 25_000));
    }
}
