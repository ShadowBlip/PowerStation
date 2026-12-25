use crate::performance::gpu::tdp::{TDPError, TDPResult};

use rog_platform::{
    error::PlatformError,
    firmware_attributes::{AttrValue, FirmwareAttributes},
    platform::RogPlatform,
};

impl From<PlatformError> for TDPError {
    fn from(value: PlatformError) -> Self {
        Self::FailedOperation(value.to_string())
    }
}

fn read_error(err: PlatformError) -> TDPError {
    match err {
        PlatformError::AttrNotFound(_) | PlatformError::NotSupported => {
            TDPError::FeatureUnsupported
        }
        PlatformError::Io(e) | PlatformError::Udev(_, e)
            if e.kind() == std::io::ErrorKind::NotFound
                || e.raw_os_error() == Some(libc::ENODEV) =>
        {
            TDPError::FeatureUnsupported
        }
        err => err.into(),
    }
}

/// Only a missing pre-write control permits fallback. Once SPL changes, the
/// difference between SPL and SPPT is unreliable until boost is restored.
async fn try_write_spl<F: std::future::Future<Output = TDPResult<()>>>(
    retry: &mut Option<f64>,
    allowance: impl std::future::Future<Output = TDPResult<f64>>,
    write_spl: impl FnOnce() -> TDPResult<()>,
    restore_boost: impl FnOnce(f64) -> F,
) -> TDPResult<bool> {
    let boost = match *retry {
        Some(boost) => boost,
        None => match allowance.await {
            Err(TDPError::FeatureUnsupported) => return Ok(false),
            result => result?,
        },
    };
    write_spl()?;
    *retry = Some(boost);
    restore_boost(boost).await.map_err(|err| {
        TDPError::FailedOperation(format!("SPL changed, but restoring boost failed: {err:?}"))
    })?;
    *retry = None;
    Ok(true)
}

/// Implementation of asus-wmi sysfs
/// See https://www.kernel.org/doc/html/v6.8-rc4/admin-guide/abi-testing.html#abi-sys-devices-platform-platform-ppt-apu-sppt
pub struct AsusWmi {
    retry_boost: Option<f64>,
    attributes: FirmwareAttributes,
    platform: RogPlatform,
    has_limits: bool,
}

impl AsusWmi {
    /// test if we are in an asus system with asus-wmi loaded
    pub async fn new() -> Option<Self> {
        match RogPlatform::new() {
            Ok(platform) => {
                log::info!("Module asus-wmi found");
                let attributes = FirmwareAttributes::new();
                // Legacy probes enumerate sysfs attributes. Cache support, not wattages.
                let has_limits = (attributes.ppt_pl1_spl().is_some() || platform.has_ppt_pl1_spl())
                    && (attributes.ppt_platform_sppt().is_some()
                        || platform.has_ppt_platform_sppt());
                Some(Self {
                    retry_boost: None,
                    attributes,
                    platform,
                    has_limits,
                })
            }
            Err(err) => {
                log::info!("Module asus-wmi not found: {err:?}");
                None
            }
        }
    }

    /// Returns the currently set STAPM value
    pub async fn tdp(&self) -> TDPResult<f64> {
        let attr = self.attributes.ppt_pl1_spl();
        let Some(attr) = attr else {
            return Ok(self.platform.get_ppt_pl1_spl().map_err(read_error)? as f64);
        };

        match attr.current_value().map_err(read_error)? {
            AttrValue::Integer(value) => Ok(value as f64),
            _ => Err(TDPError::FailedOperation("Failed to read SPL.".into())),
        }
    }

    pub async fn try_set_tdp(&mut self, value: f64) -> TDPResult<bool> {
        if !value.is_finite() || value < 1.0 {
            return Err(TDPError::InvalidArgument(
                "TDP must be finite and at least 1 W".to_string(),
            ));
        }
        if !self.has_limits {
            return Ok(false);
        }

        let mut retry = self.retry_boost;
        let result = try_write_spl(
            &mut retry,
            self.boost(),
            || self.set_spl(value),
            |boost| self.write_boost(boost),
        )
        .await;
        self.retry_boost = retry;
        result
    }

    fn set_spl(&self, value: f64) -> TDPResult<()> {
        if value > u8::MAX as f64 {
            return Err(TDPError::InvalidArgument("SPL cannot exceed 255 W".into()));
        }
        let attr = self.attributes.ppt_pl1_spl();

        if let Some(attr) = attr {
            let val = AttrValue::Integer(value as i32);
            match attr.set_current_value(val) {
                Ok(_) => {
                    log::info!("Set SPL to {value}");
                }
                Err(e) => {
                    return Err(TDPError::FailedOperation(format!(
                        "Failed to set SPL: {e:?}"
                    )));
                }
            }
        } else {
            self.platform.set_ppt_pl1_spl(value as u8)?;
        }

        Ok(())
    }

    /// Returns the current difference between STAPM and SPPT
    pub async fn boost(&self) -> TDPResult<f64> {
        let stapm = self.tdp().await?;

        let attr = self.attributes.ppt_platform_sppt();

        let slow_ppt = match attr {
            Some(attr) => match attr.current_value().map_err(read_error)? {
                AttrValue::Integer(value) => value as f64,
                _ => return Err(TDPError::FailedOperation("Failed to read SPPT.".into())),
            },
            None => self.platform.get_ppt_platform_sppt().map_err(read_error)? as f64,
        };

        let boost = slow_ppt - stapm;
        log::info!("Found current boost: {boost}");
        Ok(boost)
    }

    pub async fn try_set_boost(&mut self, value: f64) -> TDPResult<bool> {
        if !self.has_limits {
            return Ok(false);
        }
        match self.write_boost(value).await {
            Ok(()) => {
                self.retry_boost = None;
                Ok(true)
            }
            Err(TDPError::FeatureUnsupported) if self.retry_boost.is_none() => Ok(false),
            Err(err) => Err(err),
        }
    }

    async fn write_boost(&self, value: f64) -> TDPResult<()> {
        let stapm = self.tdp().await?;
        if !(1.0..=u8::MAX as f64).contains(&(stapm + value)) {
            return Err(TDPError::InvalidArgument(
                "Combined TDP + Boost value must be between 1 and 255".to_string(),
            ));
        }
        let sppt_val = (stapm + value) as i32;

        // ppt_platform_sppt will set sppt to value and fppt to value + 25%
        let attr = self.attributes.ppt_platform_sppt();
        let Some(attr) = attr else {
            return Ok(self.platform.set_ppt_platform_sppt(sppt_val as u8)?);
        };

        let boost = AttrValue::Integer(sppt_val);
        match attr.set_current_value(boost) {
            Ok(_) => {
                log::info!("Set SPPT to {value}");
            }
            Err(e) => {
                return Err(TDPError::FailedOperation(format!(
                    "Failed to set SPPT: {e:?}"
                )));
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future::ready};

    #[tokio::test]
    async fn missing_controls_allow_fallback_before_either_write() {
        for error in [
            PlatformError::AttrNotFound("ppt_platform_sppt".into()),
            PlatformError::Io(std::io::ErrorKind::NotFound.into()),
            PlatformError::Udev(
                "asus-nb-wmi".into(),
                std::io::Error::from_raw_os_error(libc::ENODEV),
            ),
        ] {
            let result = try_write_spl(
                &mut None,
                ready(Err(read_error(error))),
                || unreachable!(),
                |_| ready(Ok(())),
            )
            .await;
            assert!(matches!(result, Ok(false)));
        }
    }

    #[tokio::test]
    async fn retry_after_partial_spl_write_preserves_the_original_boost() {
        let spl = Cell::new(25.0);
        let sppt = Cell::new(30.0);
        let mut retry = None;
        for fail in [true, false] {
            let result = try_write_spl(
                &mut retry,
                async { Ok(sppt.get() - spl.get()) },
                || {
                    spl.set(15.0);
                    Ok(())
                },
                |boost| {
                    if fail {
                        return ready(Err(TDPError::FeatureUnsupported));
                    }
                    sppt.set(spl.get() + boost);
                    ready(Ok(()))
                },
            )
            .await;
            if fail {
                assert!(matches!(result, Err(TDPError::FailedOperation(_))));
                assert_eq!((spl.get(), sppt.get()), (15.0, 30.0));
            } else {
                assert!(result.unwrap());
                assert_eq!((spl.get(), sppt.get()), (15.0, 20.0));
                assert!(retry.is_none());
            }
        }
    }
}
