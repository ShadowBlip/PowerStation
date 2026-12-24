use std::{collections::HashMap, fs, io, path::PathBuf};

use udev::Device;

use super::ppt::{PptControl, Read, Targets};

use crate::performance::gpu::{
    platform::hardware::Hardware,
    tdp::{HardwareAccess, TDPError, TDPResult},
};

/// Amount to scale the TDP values by. E.g. 15 == 15000000
const TDP_SCALE: f64 = 1000000.0;

/// Hwmon implementation of TDP control
pub struct Hwmon {
    /// Detected hardware TDP limits
    hardware: Option<Hardware>,
    /// Udev device used to set/get sysfs properties
    device: Device,
    pub(super) targets: Targets,
    /// Mapping of attribute labels to their attribute path. In the hwmon
    /// interface there are typically "*_label" attributes which name a particular
    /// set of attributes that denotes its function. For example, an interface
    /// with the attributes:
    ///   ["power1_cap", "power1_label, power2_cap, power2_label"]
    /// Would have this mapping created:
    ///   {"slowPPT": "power1", "fastPPT": "power2"}
    label_map: HashMap<String, String>,
}

impl Hwmon {
    pub fn new(path: &str) -> Result<Self, io::Error> {
        // Discover the hwmon path for the device
        let mut hwmon_path = None;
        let search_path = PathBuf::from(format!("{path}/device/hwmon"));
        let dir = fs::read_dir(search_path.as_path())?;
        for entry in dir {
            let path = entry?.path();
            if !path.is_dir() {
                continue;
            }
            hwmon_path = Some(search_path.join(path));
        }

        // Ensure a valid hwmon path was found
        let Some(hwmon_path) = hwmon_path else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "No valid hwmon interface found",
            ));
        };
        log::debug!("Found hwmon interface: {hwmon_path:?}");

        // Use udev to read/write attributes
        let device = Device::from_syspath(hwmon_path.as_path())?;

        // Create a mapping of attribute labels to their corresponding attribute.
        let mut label_map = HashMap::new();
        for attrib in device.attributes() {
            log::debug!(
                "Found device attribute: {:?}: {:?}",
                attrib.name(),
                attrib.value()
            );
            let name = attrib.name().to_string_lossy();
            if !name.ends_with("_label") {
                continue;
            }

            let key = attrib.value().to_string_lossy().to_string();
            let Some(value) = name.strip_suffix("_label").map(String::from) else {
                continue;
            };

            label_map.insert(key, value);
        }

        // Get the hardware limits
        let hardware = Self::get_limits(&device, &label_map);

        let hwmon = Self {
            hardware,
            device,
            targets: Targets::default(),
            label_map,
        };

        Ok(hwmon)
    }

    /// Returns the detected TDP limits
    fn get_limits(device: &Device, label_map: &HashMap<String, String>) -> Option<Hardware> {
        let prefix = label_map.get("fastPPT")?;

        let cap_max = format!("{prefix}_cap_max");
        let max_value = device.attribute_value(cap_max)?.to_str()?;
        let max_value: f64 = max_value.parse().ok()?;
        let cap_min = format!("{prefix}_cap_min");
        let min_value = device.attribute_value(cap_min)?.to_str()?;
        let min_value: f64 = min_value.parse().ok()?;

        let hardware = Hardware {
            min_tdp: (min_value / TDP_SCALE),
            max_tdp: (max_value / TDP_SCALE),
            max_boost: 0.0,
        };

        Some(hardware)
    }

    fn read_cap(&self, label: &str) -> TDPResult<u64> {
        let prefix = self
            .label_map
            .get(label)
            .ok_or(TDPError::FeatureUnsupported)?;
        // libudev caches sysattrs, including our writes. Read live caps to see firmware clamps.
        let path = self.device.syspath().join(format!("{prefix}_cap"));
        let value = match fs::read_to_string(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(TDPError::FeatureUnsupported)
            }
            result => result?,
        };
        // amdgpu emits a lone newline when the cap is unavailable.
        let value = value.trim();
        if value.is_empty() {
            return Err(TDPError::FeatureUnsupported);
        }
        value
            .parse()
            .map_err(|e| TDPError::IOError(format!("{}: {e}", path.display())))
    }

    fn cached_cap(&self, label: &str) -> TDPResult<u64> {
        let prefix = self
            .label_map
            .get(label)
            .ok_or(TDPError::FeatureUnsupported)?;
        self.device
            .attribute_value(format!("{prefix}_cap"))
            .and_then(|v| v.to_str())
            .and_then(|v| v.trim().parse().ok())
            .ok_or(TDPError::FeatureUnsupported)
    }

    fn write_cap(&mut self, label: &str, watts: f64) -> TDPResult<()> {
        let prefix = self
            .label_map
            .get(label)
            .ok_or(TDPError::FeatureUnsupported)?;
        let microwatts = (watts * TDP_SCALE) as u64;
        self.device
            .set_attribute_value(format!("{prefix}_cap"), microwatts.to_string().as_str())?;
        Ok(())
    }
}

impl HardwareAccess for Hwmon {
    fn hardware(&self) -> Option<&Hardware> {
        self.hardware.as_ref()
    }
}

impl PptControl for Hwmon {
    fn targets(&mut self) -> &mut Targets {
        &mut self.targets
    }

    fn read_tdp(&self, purpose: Read) -> TDPResult<f64> {
        let slow = match self.read_cap("slowPPT") {
            Err(TDPError::FeatureUnsupported)
                if matches!(purpose, Read::Telemetry) && self.targets.active() =>
            {
                self.cached_cap("slowPPT")?
            }
            result => result?,
        };
        Ok(slow as f64 / TDP_SCALE)
    }

    fn read_boost(&self, purpose: Read) -> TDPResult<f64> {
        let live = self
            .read_cap("slowPPT")
            .and_then(|slow| self.read_cap("fastPPT").map(|fast| (slow, fast)));
        // zbus may read back immediately after a write while a cap is unavailable.
        // Use the legacy cache only for telemetry, and don't mix live and cached caps.
        let (slow, fast) = match live {
            Err(TDPError::FeatureUnsupported)
                if matches!(purpose, Read::Telemetry) && self.targets.active() =>
            {
                (self.cached_cap("slowPPT")?, self.cached_cap("fastPPT")?)
            }
            result => result?,
        };
        Ok(fast.saturating_sub(slow) as f64 / TDP_SCALE)
    }

    fn write_base(&mut self, tdp: f64) -> TDPResult<f64> {
        // amdgpu truncates cap writes to whole watts; use that same base for fast PPT.
        let tdp = tdp.floor();
        self.write_cap("slowPPT", tdp)?;
        Ok(tdp)
    }

    fn write_burst(&mut self, tdp: f64, boost: f64) -> TDPResult<()> {
        self.write_cap("fastPPT", tdp + boost)
    }
}

impl Hwmon {
    pub(super) fn set_boost(&mut self, value: f64) -> TDPResult<()> {
        if !self.targets.active() {
            self.read_cap("fastPPT")?;
        }
        self.change_boost(value)
    }
}
