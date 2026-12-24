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
        if !value.is_finite() || value < 1.0 {
            return Err(fdo::Error::InvalidArgs(format!("Invalid TDP: {value} W")));
        }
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
        let (result, switched) = {
            let mut device = self.dev.lock().await;
            let pinned = device.pins_limits();
            let result = device.set_boost(value).await;
            (result, pinned != device.pins_limits())
        };
        // Only a backend transition can change the base reported after a Boost write.
        if switched && result.is_ok() {
            self.t_d_p_invalidate(&emitter).await?;
        } else if matches!(
            result,
            Err(TDPError::IOError(_) | TDPError::FailedOperation(_))
        ) {
            if switched {
                self.invalidate_limits(&emitter).await;
            } else {
                let _ = self.boost_invalidate(&emitter).await;
            }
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
        let changed = self.dev.lock().await.set_power_profile(profile).await?;
        if changed {
            self.invalidate_limits(&emitter).await;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::performance::gpu::intel::tdp::Tdp;
    use std::{collections::HashMap, fs, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        process::Command,
    };
    use zbus::{
        connection::Builder,
        export::futures_core::Stream,
        zvariant::{OwnedValue, Value},
    };

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn intel_boost_write_succeeds_without_readback_or_invalidating_tdp(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let package = tempfile::tempdir()?;
        fs::write(
            package.path().join("constraint_0_power_limit_uw"),
            "15000000",
        )?;
        // The write succeeds, but reading the peak limit back produces no value.
        std::os::unix::fs::symlink(
            "/dev/null",
            package.path().join("constraint_1_power_limit_uw"),
        )?;
        let dev = TDPDevices::Intel(Tdp::with_package_domain(package.path().to_owned()));
        let iface = GPUTDPDBusIface::new(Arc::new(Mutex::new(dev)));

        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .await?;
        let server = Builder::address(address.trim())?
            .serve_at("/card", iface)?
            .build()
            .await?;
        let client = Builder::address(address.trim())?.build().await?;
        let properties = zbus::Proxy::new(
            &client,
            server.unique_name().unwrap().as_str(),
            "/card",
            "org.freedesktop.DBus.Properties",
        )
        .await?;
        let mut signals = properties.receive_signal("PropertiesChanged").await?;
        let tdp = "org.shadowblip.GPU.Card.TDP";
        let _: () = properties
            .call("Set", &(tdp, "Boost", Value::from(5.0)))
            .await?;
        assert!(properties
            .call::<_, _, OwnedValue>("Get", &(tdp, "Boost"))
            .await
            .is_err());
        let signal = std::future::poll_fn(|cx| std::pin::Pin::new(&mut signals).poll_next(cx));
        let msg = tokio::time::timeout(Duration::from_secs(5), signal)
            .await?
            .unwrap();
        let (interface, values, invalidated): (String, HashMap<String, OwnedValue>, Vec<String>) =
            msg.body().deserialize()?;
        assert_eq!(interface, tdp);
        assert!(values.is_empty());
        assert_eq!(invalidated, ["Boost"]);
        bus.kill().await?;
        Ok(())
    }
}
