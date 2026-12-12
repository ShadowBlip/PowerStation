use std::fs;

use crate::performance::gpu::tdp::{TDPError, TDPResult};

const PLATFORM_PROFILE_CLASS_PATH: &str = "/sys/class/platform-profile";

/// Sets the profile of the platform profile device with the given name.
/// Returns whether the profile changed.
pub fn set_platform_profile(name: &str, profile: &str) -> TDPResult<bool> {
    for entry in fs::read_dir(PLATFORM_PROFILE_CLASS_PATH)?.flatten() {
        let path = entry.path();
        let Ok(device_name) = fs::read_to_string(path.join("name")) else {
            continue;
        };
        if device_name.trim() != name {
            continue;
        }
        if fs::read_to_string(path.join("profile"))?.trim() == profile {
            return Ok(false);
        }
        fs::write(path.join("profile"), profile)?;
        return Ok(true);
    }
    Err(TDPError::FeatureUnsupported)
}
