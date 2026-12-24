use std::sync::Arc;
use zbus::{fdo, object_server::SignalEmitter};
use zbus_macros::interface;

use tokio::sync::Mutex;

use crate::performance::gpu::dbus::devices::TDPDevices;
use crate::performance::gpu::tdp::TDPError;
use crate::performance::gpu::tdp::TDPResult;

pub struct GPUTDPDBusIface {
    dev: Arc<Mutex<TDPDevices>>,
}

impl From<TDPError> for fdo::Error {
    fn from(val: TDPError) -> Self {
        match &val {
            TDPError::FailedOperation(err) => fdo::Error::Failed(err.to_string()),
            TDPError::FeatureUnsupported => fdo::Error::Failed(String::from("Unsupported feature")),
            TDPError::InvalidArgument(err) => fdo::Error::Failed(err.to_string()),
            TDPError::IOError(err) => fdo::Error::IOError(err.to_string()),
        }
    }
}

impl GPUTDPDBusIface {
    pub fn new(dev: Arc<Mutex<TDPDevices>>) -> GPUTDPDBusIface {
        GPUTDPDBusIface { dev }
    }

    async fn invalidate_limits(&self, emitter: &SignalEmitter<'_>) {
        if let Err(err) = fdo::Properties::properties_changed(
            emitter,
            <Self as zbus::object_server::Interface>::name(),
            Default::default(),
            std::borrow::Cow::Borrowed(&["TDP", "Boost"]),
        )
        .await
        {
            log::warn!("Failed to invalidate power limits: {err}");
        }
    }
}

#[interface(name = "org.shadowblip.GPU.Card.TDP")]
impl GPUTDPDBusIface {
    /// Get the currently set TDP value
    #[zbus(property(emits_changed_signal = "invalidates"), name = "TDP")]
    async fn tdp(&self) -> fdo::Result<f64> {
        match self.dev.lock().await.tdp().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    /// Sets the given TDP value
    #[zbus(property, name = "TDP")]
    async fn set_tdp(
        &mut self,
        value: f64,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        let result = self.dev.lock().await.set_tdp(value).await;
        // zbus only invalidates TDP on success. A TDP write also updates burst
        // limits, and a hardware error can leave only some registers updated.
        if result.is_ok() {
            self.boost_invalidate(&emitter).await?;
        } else if matches!(
            result,
            Err(TDPError::IOError(_) | TDPError::FailedOperation(_))
        ) {
            self.invalidate_limits(&emitter).await;
        }
        result.map_err(Into::into)
    }

    #[zbus(property)]
    async fn min_tdp(&self) -> fdo::Result<f64> {
        match self.dev.lock().await.min_tdp().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    #[zbus(property)]
    async fn max_tdp(&self) -> fdo::Result<f64> {
        match self.dev.lock().await.max_tdp().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    /// Additional power above TDP, in watts.
    #[zbus(property(emits_changed_signal = "invalidates"))]
    async fn boost(&self) -> fdo::Result<f64> {
        match self.dev.lock().await.boost().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    #[zbus(property)]
    async fn max_boost(&self) -> fdo::Result<f64> {
        match self.dev.lock().await.max_boost().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    #[zbus(property)]
    async fn set_boost(
        &mut self,
        value: f64,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        let result = self.dev.lock().await.set_boost(value).await;
        // Selecting a backend for Boost may also change which base TDP reports.
        if result.is_ok() {
            self.t_d_p_invalidate(&emitter).await?;
        } else if matches!(
            result,
            Err(TDPError::IOError(_) | TDPError::FailedOperation(_))
        ) {
            self.invalidate_limits(&emitter).await;
        }
        result.map_err(Into::into)
    }

    #[zbus(property)]
    async fn thermal_throttle_limit_c(&self) -> fdo::Result<f64> {
        match self.dev.lock().await.thermal_throttle_limit_c().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    #[zbus(property)]
    async fn set_thermal_throttle_limit_c(&mut self, limit: f64) -> fdo::Result<()> {
        match self
            .dev
            .lock()
            .await
            .set_thermal_throttle_limit_c(limit)
            .await
        {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    #[zbus(property)]
    async fn power_profile(&self) -> fdo::Result<String> {
        match self.dev.lock().await.power_profile().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }

    #[zbus(property)]
    async fn set_power_profile(
        &mut self,
        profile: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.dev.lock().await.set_power_profile(profile).await?;
        self.invalidate_limits(&emitter).await;
        Ok(())
    }

    #[zbus(property)]
    async fn power_profiles_available(&self) -> fdo::Result<Vec<String>> {
        match self.dev.lock().await.power_profiles_available().await {
            TDPResult::Ok(result) => Ok(result),
            TDPResult::Err(err) => Err(err.into()),
        }
    }
}
