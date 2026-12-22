use std::fs;
use std::path::{Path, PathBuf};

use crate::performance::gpu::tdp::{TDPError, TDPResult};

const PLATFORM_PROFILE_CLASS_PATH: &str = "/sys/class/platform-profile";
const CUSTOM_PROFILE: &str = "custom";

/// Returns true if a driver registered a device in the platform-profile class
pub fn is_available() -> bool {
    class_devices().is_ok_and(|devices| !devices.is_empty())
}

/// Returns the profile shared by all platform-profile devices, or "custom" if
/// they differ
pub fn common_profile() -> TDPResult<String> {
    let mut devices = class_devices()?.into_iter();
    let first = devices.next().ok_or(TDPError::FeatureUnsupported)?;
    let profile = read_profile(&first)?;
    for device in devices {
        if read_profile(&device)? != profile {
            return Ok(CUSTOM_PROFILE.to_string());
        }
    }

    Ok(profile)
}

/// Returns the profiles supported by every platform-profile device
pub fn common_choices() -> TDPResult<Vec<String>> {
    let mut devices = class_devices()?.into_iter();
    let first = devices.next().ok_or(TDPError::FeatureUnsupported)?;
    let mut choices = read_choices(&first)?;
    for device in devices {
        let device_choices = read_choices(&device)?;
        choices.retain(|choice| device_choices.contains(choice));
    }

    Ok(choices)
}

/// Sets the profile of every platform-profile device. Nothing is written
/// unless every device supports the profile.
pub fn set_common_profile(profile: &str) -> TDPResult<()> {
    if !common_choices()?.iter().any(|choice| choice == profile) {
        return Err(TDPError::InvalidArgument(format!(
            "{profile} is not supported by all platform profile devices"
        )));
    }
    for device in class_devices()? {
        fs::write(device.join("profile"), profile)?;
    }

    Ok(())
}

/// Sets the profile of the platform-profile device with the given name.
/// Returns whether the profile changed.
pub fn set_device_profile(device_name: &str, profile: &str) -> TDPResult<bool> {
    for device in class_devices()? {
        let Ok(name) = fs::read_to_string(device.join("name")) else {
            continue;
        };
        if name.trim() != device_name {
            continue;
        }
        if read_profile(&device)? == profile {
            return Ok(false);
        }
        fs::write(device.join("profile"), profile)?;
        return Ok(true);
    }

    Err(TDPError::FeatureUnsupported)
}

fn class_devices() -> TDPResult<Vec<PathBuf>> {
    let mut devices = Vec::new();
    for entry in fs::read_dir(PLATFORM_PROFILE_CLASS_PATH)? {
        devices.push(entry?.path());
    }
    devices.sort();

    Ok(devices)
}

fn read_profile(device: &Path) -> TDPResult<String> {
    Ok(fs::read_to_string(device.join("profile"))?
        .trim()
        .to_string())
}

fn read_choices(device: &Path) -> TDPResult<Vec<String>> {
    let choices = fs::read_to_string(device.join("choices"))?;

    Ok(choices.split_whitespace().map(str::to_string).collect())
}
