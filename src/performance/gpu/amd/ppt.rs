use crate::performance::gpu::tdp::{TDPError, TDPResult};

#[derive(Default)]
enum Boost {
    #[default]
    ReadDevice,
    Requested(f64),
    Partial(f64),
}

#[derive(Default)]
pub(super) struct Targets {
    ceiling: Option<f64>,
    boost: Boost,
}

impl Targets {
    pub fn active(&self) -> bool {
        self.ceiling.is_some() || !matches!(self.boost, Boost::ReadDevice)
    }

    pub fn partial(&mut self, boost: f64) {
        self.boost = Boost::Partial(boost);
    }

    #[cfg(target_arch = "x86_64")]
    pub fn change_profile(
        &mut self,
        known: &mut Option<String>,
        requested: String,
        apply: impl FnOnce(&str) -> TDPResult<()>,
    ) -> TDPResult<bool> {
        // AC power can change the hardware profile without a RyzenAdj readback.
        // The last selection tells us whether to reset limits, not whether to write.
        apply(&requested)?;
        if known.as_ref() == Some(&requested) {
            return Ok(false);
        }
        *known = Some(requested);
        self.reset();
        Ok(true)
    }

    pub fn reset(&mut self) {
        // A profile change doesn't prove a partial write was repaired.
        if !matches!(self.boost, Boost::Partial(_)) {
            *self = Self::default();
        }
    }
}

pub(super) enum Read {
    Telemetry,
    ForWrite,
}

pub(super) trait PptControl {
    fn targets(&mut self) -> &mut Targets;
    fn read_tdp(&self, purpose: Read) -> TDPResult<f64>;
    fn read_boost(&self, purpose: Read) -> TDPResult<f64>;
    fn write_base(&mut self, tdp: f64) -> TDPResult<f64>;
    fn write_burst(&mut self, tdp: f64, boost: f64) -> TDPResult<()>;

    fn pins_limits(&mut self) -> bool {
        self.targets().active()
    }

    async fn tdp(&self) -> TDPResult<f64> {
        self.read_tdp(Read::Telemetry)
    }
    async fn boost(&self) -> TDPResult<f64> {
        self.read_boost(Read::Telemetry)
    }
    async fn set_tdp(&mut self, value: f64) -> TDPResult<()> {
        self.change_tdp(value)
    }
    async fn set_boost(&mut self, value: f64) -> TDPResult<()> {
        self.change_boost(value)
    }

    fn change_tdp(&mut self, tdp: f64) -> TDPResult<()> {
        if !tdp.is_finite() || tdp < 1.0 {
            return Err(TDPError::InvalidArgument(format!("Invalid TDP: {tdp} W")));
        }
        let boost = match self.targets().boost {
            Boost::Requested(watts) | Boost::Partial(watts) => watts,
            Boost::ReadDevice => self.read_boost(Read::ForWrite)?,
        };
        let tdp = self.write_base(tdp)?;
        // If a later write fails, never infer boost from the half-written registers.
        self.targets().ceiling = Some(tdp);
        self.targets().partial(boost);
        self.write_burst(tdp, boost)?;
        self.targets().boost = Boost::ReadDevice;
        Ok(())
    }

    fn change_boost(&mut self, boost: f64) -> TDPResult<()> {
        if !boost.is_finite() || boost < 0.0 {
            return Err(TDPError::InvalidArgument(format!(
                "Invalid boost: {boost} W"
            )));
        }
        let observed = self.read_tdp(Read::ForWrite)?;
        if !observed.is_finite() || observed < 1.0 {
            return Err(TDPError::FailedOperation(format!(
                "Invalid TDP readback: {observed} W"
            )));
        }
        // High readback can predate a reduction; low readback can be a real firmware clamp.
        let ceiling = self.targets().ceiling;
        let tdp = ceiling.map_or(observed, |limit| limit.min(observed));
        self.write_burst(tdp, boost)?;
        let targets = self.targets();
        if ceiling == Some(observed) {
            targets.ceiling = None;
        }
        targets.boost = Boost::Requested(boost);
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
        allowance: f64,
        base: Option<f64>,
        burst: Option<(f64, f64)>,
        fail_live_read: bool,
        fail_burst: bool,
    }

    impl Device {
        fn new(observed: f64, allowance: f64) -> Self {
            Self {
                observed,
                allowance,
                ..Self::default()
            }
        }

        fn read_limit(&self, purpose: Read, watts: f64) -> TDPResult<f64> {
            if self.fail_live_read && matches!(purpose, Read::ForWrite) {
                return Err(TDPError::FailedOperation("live read failed".into()));
            }
            Ok(watts)
        }
    }

    impl PptControl for Device {
        fn targets(&mut self) -> &mut Targets {
            &mut self.targets
        }
        fn read_tdp(&self, purpose: Read) -> TDPResult<f64> {
            self.read_limit(purpose, self.observed)
        }
        fn read_boost(&self, purpose: Read) -> TDPResult<f64> {
            self.read_limit(purpose, self.allowance)
        }
        fn write_base(&mut self, tdp: f64) -> TDPResult<f64> {
            let tdp = tdp.floor();
            self.base = Some(tdp);
            Ok(tdp)
        }
        fn write_burst(&mut self, tdp: f64, boost: f64) -> TDPResult<()> {
            if self.fail_burst {
                return Err(TDPError::FailedOperation("burst write failed".into()));
            }
            self.burst = Some((tdp, boost));
            Ok(())
        }
    }

    #[test]
    fn repeated_boost_cannot_undo_a_reduction_until_readback_catches_up() {
        let mut d = Device::new(55.0, 5.0);
        d.change_tdp(20.8).unwrap();
        assert_eq!(d.burst.take(), Some((20.0, 5.0)));
        for boost in [0.0, 2.5] {
            d.change_boost(boost).unwrap();
            assert_eq!(d.burst.take(), Some((20.0, boost)));
        }
        d.observed = 20.0;
        d.change_boost(0.0).unwrap();
        d.observed = 30.0;
        d.change_boost(0.0).unwrap();
        assert_eq!(d.burst, Some((30.0, 0.0)));
    }

    #[test]
    fn only_explicit_boost_carries_over_and_only_once() {
        let mut d = Device::new(10.0, 5.0);
        d.change_boost(0.0).unwrap();
        assert!(d.change_tdp(f64::NAN).is_err());
        d.change_tdp(20.0).unwrap();
        assert_eq!(d.burst, Some((20.0, 0.0)));
        d.allowance = 2.0;
        d.change_tdp(25.0).unwrap();
        assert_eq!(d.burst, Some((25.0, 2.0)));
        d.allowance = 0.0;
        d.change_tdp(30.0).unwrap();
        assert_eq!(d.burst, Some((30.0, 0.0)));
    }

    #[test]
    fn lower_reading_wins_without_losing_explicit_boost() {
        let mut d = Device::new(10.0, 0.0);
        d.change_tdp(15.0).unwrap();
        d.change_boost(5.0).unwrap();
        assert_eq!(d.burst, Some((10.0, 5.0)));
        d.change_tdp(15.0).unwrap();
        assert_eq!(d.burst, Some((15.0, 5.0)));
    }

    #[test]
    fn tdp_retry_repairs_partial_write_without_inheriting_a_false_boost() {
        let mut d = Device::new(55.0, 5.0);
        d.fail_burst = true;
        assert!(d.change_tdp(20.0).is_err());
        assert_eq!(d.base, Some(20.0));
        assert!(d.targets.active());
        d.allowance = 40.0;
        d.targets.reset();
        assert!(d.targets.active());
        d.fail_burst = false;
        d.change_tdp(20.0).unwrap();
        assert_eq!(d.burst, Some((20.0, 5.0)));
    }

    #[test]
    fn stale_telemetry_cannot_supply_either_setter() {
        let mut d = Device::new(20.0, 5.0);
        d.fail_live_read = true;
        assert_eq!(d.read_tdp(Read::Telemetry).unwrap(), 20.0);
        assert_eq!(d.read_boost(Read::Telemetry).unwrap(), 5.0);
        assert!(d.change_tdp(15.0).is_err());
        assert!(d.change_boost(10.0).is_err());
        assert_eq!(d.base, None);
        assert_eq!(d.burst, None);
    }

    #[test]
    fn rejected_boost_does_not_replace_explicit_zero() {
        let mut d = Device::new(20.0, 5.0);
        d.change_boost(0.0).unwrap();
        d.fail_burst = true;
        assert!(d.change_boost(10.0).is_err());
        d.fail_burst = false;
        d.change_tdp(15.0).unwrap();
        assert_eq!(d.burst, Some((15.0, 0.0)));
    }

    #[test]
    fn profile_reset_releases_the_ceiling_and_pending_boost() {
        let mut d = Device::new(30.0, 5.0);
        d.change_tdp(10.0).unwrap();
        assert!(d.targets.active());
        d.targets.reset();
        assert!(!d.targets.active());
        d.change_boost(0.0).unwrap();
        assert_eq!(d.burst, Some((30.0, 0.0)));
        assert!(d.targets.active());
        d.targets.reset();
        assert!(!d.targets.active());
        d.change_tdp(15.0).unwrap();
        assert_eq!(d.burst, Some((15.0, 5.0)));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn reselecting_restores_the_profile_without_undoing_a_tdp_reduction() {
        let mut known = None;
        let profile = "power-saving";
        let mut d = Device::new(55.0, 5.0);
        assert!(d
            .targets
            .change_profile(&mut known, profile.into(), |_| Ok(()))
            .unwrap());
        d.change_tdp(20.0).unwrap();
        let mut active = String::from("max-performance");
        assert!(!d
            .targets
            .change_profile(&mut known, profile.into(), |name| {
                active = name.to_owned();
                Ok(())
            })
            .unwrap());
        assert_eq!(active, profile);
        d.change_boost(0.0).unwrap();
        assert_eq!(d.burst, Some((20.0, 0.0)));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn failed_fast_ppt_keeps_the_allowance_used_for_slow_ppt() {
        use super::super::ryzenadj::write_ppt_limits;

        let mut d = Device::new(20.0, 40.0);
        d.change_boost(0.0).unwrap();
        let result = write_ppt_limits(
            &mut d.targets,
            20.0,
            10.0,
            |_| Err(TDPError::FailedOperation("slow PPT rejected".into())),
            |_| panic!("fast PPT must not be written after slow PPT fails"),
        );
        assert!(matches!(
            result,
            Err(TDPError::FailedOperation(message)) if message == "slow PPT rejected"
        ));
        d.change_tdp(15.0).unwrap();
        assert_eq!(d.burst, Some((15.0, 0.0)));

        d.targets.reset();
        let mut slow = 0;
        let result = write_ppt_limits(
            &mut d.targets,
            20.0,
            4.0,
            |milliwatts| {
                slow = milliwatts;
                Ok(())
            },
            |milliwatts| {
                assert_eq!(milliwatts, 30_000);
                Err(TDPError::FailedOperation("fast PPT rejected".into()))
            },
        );
        assert!(matches!(
            result,
            Err(TDPError::FailedOperation(message)) if message == "fast PPT rejected"
        ));
        assert_eq!(slow, 24_000);
        assert!(d.targets.active());
        d.targets.reset();
        assert!(d.targets.active());
        d.change_tdp(15.0).unwrap();
        assert_eq!(d.burst, Some((15.0, 4.0)));
    }
}
