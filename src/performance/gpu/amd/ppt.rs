use std::time::{Duration, SystemTime};

use crate::performance::gpu::tdp::{TDPError, TDPResult};

// Bridge adjacent property writes, not later profile or power-source changes.
// SystemTime includes suspend time; a backwards clock step expires the target.
const READBACK_GRACE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Targets {
    tdp: Option<(SystemTime, f64)>,
    boost: Option<(SystemTime, f64)>,
}

fn recent(target: Option<(SystemTime, f64)>) -> Option<f64> {
    let (written, watts) = target?;
    (written.elapsed().ok()? < READBACK_GRACE).then_some(watts)
}

pub(super) trait PptControl {
    fn targets(&mut self) -> &mut Targets;
    fn read_tdp(&self) -> TDPResult<f64>;
    fn read_boost(&self) -> TDPResult<f64>;
    fn write_base(&mut self, tdp: f64) -> TDPResult<()>;
    fn write_burst(&mut self, tdp: f64, boost: f64) -> TDPResult<()>;

    fn change_tdp(&mut self, tdp: f64) -> TDPResult<()> {
        if !tdp.is_finite() || tdp < 1.0 {
            return Err(TDPError::InvalidArgument(format!("Invalid TDP: {tdp} W")));
        }
        let boost = match recent(self.targets().boost) {
            Some(value) => value,
            None => self.read_boost()?,
        };
        // A partial write makes the previous targets unreliable.
        *self.targets() = Targets::default();
        self.write_base(tdp)?;
        self.write_burst(tdp, boost)?;
        let now = SystemTime::now();
        *self.targets() = Targets {
            tdp: Some((now, tdp)),
            boost: Some((now, boost)),
        };
        Ok(())
    }

    fn change_boost(&mut self, boost: f64) -> TDPResult<()> {
        if !boost.is_finite() || boost < 0.0 {
            return Err(TDPError::InvalidArgument(format!(
                "Invalid boost: {boost} W"
            )));
        }
        let observed = self.read_tdp()?;
        if !observed.is_finite() || observed < 1.0 {
            return Err(TDPError::FailedOperation(format!(
                "Invalid TDP readback: {observed} W"
            )));
        }
        // A high reading may predate a reduction. A low reading may be a real
        // firmware clamp, even immediately after requesting an increase.
        let targets = std::mem::take(self.targets());
        let tdp = recent(targets.tdp).map_or(observed, |requested| requested.min(observed));
        self.write_burst(tdp, boost)?;
        *self.targets() = Targets {
            tdp: targets.tdp,
            boost: Some((SystemTime::now(), boost)),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Device {
        targets: Targets,
        observed: f64,
        base: f64,
        burst: f64,
        fail_burst: bool,
    }

    impl PptControl for Device {
        fn targets(&mut self) -> &mut Targets {
            &mut self.targets
        }

        fn read_tdp(&self) -> TDPResult<f64> {
            Ok(self.observed)
        }

        fn read_boost(&self) -> TDPResult<f64> {
            Ok(5.0)
        }

        fn write_base(&mut self, tdp: f64) -> TDPResult<()> {
            self.base = tdp;
            Ok(())
        }

        fn write_burst(&mut self, tdp: f64, boost: f64) -> TDPResult<()> {
            if self.fail_burst {
                return Err(TDPError::FailedOperation("burst write failed".into()));
            }
            self.burst = tdp + boost;
            Ok(())
        }
    }

    #[test]
    fn stale_readback_cannot_undo_a_reduction_in_either_order() {
        for boost in [0.0, 2.5] {
            let mut d = Device {
                observed: 55.0,
                ..Device::default()
            };
            d.change_tdp(20.0).unwrap();
            assert_eq!(d.burst, 25.0);
            d.change_boost(boost).unwrap();
            assert_eq!((d.base, d.burst), (20.0, 20.0 + boost));
            d.change_tdp(15.0).unwrap();
            assert_eq!((d.base, d.burst), (15.0, 15.0 + boost));
        }
    }

    #[test]
    fn lower_firmware_limits_win_and_old_requests_expire() {
        let mut d = Device {
            observed: 15.0,
            ..Device::default()
        };
        d.change_tdp(30.0).unwrap();
        d.change_boost(0.0).unwrap();
        assert_eq!(d.burst, 15.0);

        d.targets.tdp = Some((SystemTime::UNIX_EPOCH, 30.0));
        d.observed = 40.0;
        d.change_boost(0.0).unwrap();
        assert_eq!(d.burst, 40.0);
        d.targets.boost = Some((SystemTime::UNIX_EPOCH, 0.0));
        d.change_tdp(20.0).unwrap();
        assert_eq!(d.burst, 25.0);
    }

    #[test]
    fn partial_failure_does_not_carry_targets_into_the_next_write() {
        let mut d = Device {
            observed: 20.0,
            ..Device::default()
        };
        d.change_boost(0.0).unwrap();
        d.fail_burst = true;
        assert!(d.change_tdp(10.0).is_err());
        assert_eq!((d.base, d.burst), (10.0, 20.0));
        d.fail_burst = false;
        d.change_tdp(15.0).unwrap();
        assert_eq!(d.burst, 20.0);

        d.fail_burst = true;
        assert!(d.change_boost(0.0).is_err());
        d.fail_burst = false;
        d.change_boost(1.0).unwrap();
        assert_eq!(d.burst, 21.0);
    }
}
