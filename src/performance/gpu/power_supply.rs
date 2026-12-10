use std::{io, sync::Arc, time::Duration};

use tokio::{io::unix::AsyncFd, sync::Mutex, time::sleep};
use udev::{EventType, MonitorBuilder};

use crate::performance::gpu::dbus::devices::TDPDevices;

/// Firmware can update the power limits more than once after a power supply
/// change: the Acer Predator Atlas 8 writes them again about 4 s after the
/// charger is removed. Check the limits this many times, once per interval.
const REAPPLY_CHECKS: u32 = 10;
const REAPPLY_INTERVAL: Duration = Duration::from_secs(1);

/// Reapply the requested TDP after power supply changes. Some firmware, such
/// as the Acer Predator Atlas 8's, resets the package power limits when the
/// charger is connected or removed.
pub async fn reapply_tdp_on_change(devices: Vec<Arc<Mutex<TDPDevices>>>) -> io::Result<()> {
    let socket = MonitorBuilder::new()?
        .match_subsystem("power_supply")?
        .listen()?;
    let socket = AsyncFd::new(socket)?;
    loop {
        let mut guard = socket.readable().await?;
        let changes = guard
            .get_inner()
            .iter()
            .filter(|event| event.event_type() == EventType::Change)
            .count();
        guard.clear_ready();
        if changes == 0 {
            continue;
        }

        for _ in 0..REAPPLY_CHECKS {
            sleep(REAPPLY_INTERVAL).await;
            reapply(&devices).await;
        }
    }
}

async fn reapply(devices: &[Arc<Mutex<TDPDevices>>]) {
    for device in devices {
        if let Err(err) = device.lock().await.reapply().await {
            log::warn!("Failed to reapply TDP after power supply change: {err:?}");
        }
    }
}
