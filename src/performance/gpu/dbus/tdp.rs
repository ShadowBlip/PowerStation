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
        if !value.is_finite() {
            return Err(fdo::Error::InvalidArgs(format!("Invalid Boost: {value} W")));
        }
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
    use std::{
        fs,
        pin::Pin,
        process::Stdio,
        task::{Context, Poll, Waker},
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        process::Command,
    };
    use zbus::{
        connection::Builder, export::futures_core::Stream, object_server::Interface,
        zvariant::Value,
    };

    async fn set_limit(
        properties: &fdo::PropertiesProxy<'_>,
        signals: &mut fdo::PropertiesChangedStream,
        name: &str,
        value: f64,
        expected: &[&str],
    ) -> fdo::Result<()> {
        let interface = GPUTDPDBusIface::name();
        let result = properties
            .set(interface.clone(), name, Value::from(value))
            .await;

        // The client queues the service's signals before receiving its Set reply.
        let mut cx = Context::from_waker(Waker::noop());
        let mut invalidated = Vec::new();
        loop {
            match Pin::new(&mut *signals).poll_next(&mut cx) {
                Poll::Ready(Some(signal)) => {
                    let args = signal.args()?;
                    assert_eq!(args.interface_name(), &interface);
                    assert!(args.changed_properties().is_empty());
                    invalidated.extend(
                        args.invalidated_properties()
                            .iter()
                            .map(|name| name.to_string()),
                    );
                }
                Poll::Ready(None) => panic!("PropertiesChanged stream closed"),
                Poll::Pending => break,
            }
        }
        invalidated.sort_unstable();
        assert_eq!(
            invalidated.as_slice(),
            expected,
            "setting {name} to {value}"
        );
        result
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn intel_power_limit_writes_invalidate_without_readback(
    ) -> Result<(), Box<dyn std::error::Error>> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let package = tempfile::tempdir()?;
            let pl1 = package.path().join("constraint_0_power_limit_uw");
            let pl2 = package.path().join("constraint_1_power_limit_uw");
            fs::write(&pl1, "15000000")?;
            fs::write(&pl2, "15000000")?;
            let assert_limits = |base: &str, peak: &str| -> std::io::Result<()> {
                assert_eq!(fs::read_to_string(&pl1)?, base);
                assert_eq!(fs::read_to_string(&pl2)?, peak);
                Ok(())
            };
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
            let properties =
                fdo::PropertiesProxy::new(&client, server.unique_name().unwrap().as_str(), "/card")
                    .await?;
            let mut signals = properties.receive_properties_changed().await?;

            set_limit(&properties, &mut signals, "Boost", 5.0, &["Boost"]).await?;
            assert_limits("15000000", "20000000")?;

            set_limit(&properties, &mut signals, "TDP", 12.0, &["Boost", "TDP"]).await?;
            assert_limits("12000000", "17000000")?;

            for name in ["TDP", "Boost"] {
                for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                    let error = set_limit(&properties, &mut signals, name, value, &[])
                        .await
                        .expect_err("nonfinite limit was accepted");
                    assert!(matches!(error, fdo::Error::InvalidArgs(_)), "{error}");
                    assert_limits("12000000", "17000000")?;
                }
            }

            // Keep PL2 writable but unreadable as a number throughout the Set.
            fs::remove_file(&pl2)?;
            std::os::unix::fs::symlink("/dev/null", &pl2)?;
            set_limit(&properties, &mut signals, "Boost", 5.0, &["Boost"]).await?;
            let error = properties
                .get(GPUTDPDBusIface::name(), "Boost")
                .await
                .expect_err("Boost was readable from /dev/null");
            assert!(matches!(error, fdo::Error::Failed(_)), "{error}");

            bus.kill().await?;
            Ok(())
        })
        .await
        .expect("private D-Bus test timed out")
    }
}
