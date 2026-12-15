use std::time::Duration;

const DEGRADED_SAMPLES_BEFORE_RECOVERY: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoolingSafetyState {
    #[default]
    Unarmed,
    DriverReportedAuto,
    CustomDraft,
    ValidationRequired,
    Applying,
    CustomActive,
    MonitoringDegraded,
    RecoveryRequired,
    Recovering,
    RecoveryFailed,
    LockedOut,
}

impl CoolingSafetyState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unarmed => "unarmed",
            Self::DriverReportedAuto => "driver_reported_auto",
            Self::CustomDraft => "custom_draft",
            Self::ValidationRequired => "validation_required",
            Self::Applying => "applying",
            Self::CustomActive => "custom_active",
            Self::MonitoringDegraded => "monitoring_degraded",
            Self::RecoveryRequired => "recovery_required",
            Self::Recovering => "recovering",
            Self::RecoveryFailed => "recovery_failed",
            Self::LockedOut => "locked_out",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FanGuardianStatus {
    pub available: bool,
    pub state: String,
    pub recovery_armed: bool,
    pub recovery_attempts: u8,
    pub last_recovery_result: String,
}

pub fn fan_stall_detected(
    rpm: Option<u32>,
    minimum_active_rpm: Option<u32>,
    temperature_c: Option<f32>,
    cooling_expected_from_c: Option<u8>,
) -> bool {
    temperature_c
        .zip(cooling_expected_from_c)
        .is_some_and(|(temperature, threshold)| {
            temperature.is_finite()
                && temperature >= f32::from(threshold)
                && rpm
                    .zip(minimum_active_rpm)
                    .is_some_and(|(rpm, minimum)| rpm < minimum)
        })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoolingObservation {
    pub custom_active: bool,
    pub identity_verified: bool,
    pub suspended: bool,
    pub sample_age: Option<Duration>,
    /// True only when the backend exposes source-side sample age/validity, not
    /// merely the time this process collected the sysfs value.
    pub source_age_verified: bool,
    pub temperatures_available: bool,
    pub terminal_temperature_reached: bool,
    pub fan_rpm_available: bool,
    pub fan_stall_detected: bool,
    pub cooling_expected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoolingAction {
    None,
    RestoreFirmwareAuto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CoolingSafetyMachine {
    state: CoolingSafetyState,
    degraded_samples: u8,
}

impl CoolingSafetyMachine {
    pub fn with_state(state: CoolingSafetyState) -> Self {
        Self {
            state,
            degraded_samples: 0,
        }
    }

    pub fn state(self) -> CoolingSafetyState {
        self.state
    }

    pub fn begin_apply(&mut self, supervision_ready: bool) -> bool {
        if !matches!(
            self.state,
            CoolingSafetyState::Unarmed
                | CoolingSafetyState::DriverReportedAuto
                | CoolingSafetyState::CustomActive
        ) || !supervision_ready
        {
            self.state = CoolingSafetyState::ValidationRequired;
            return false;
        }
        self.state = CoolingSafetyState::Applying;
        true
    }

    pub fn confirm_active(&mut self, readback_verified: bool) -> bool {
        if self.state != CoolingSafetyState::Applying || !readback_verified {
            self.state = CoolingSafetyState::RecoveryRequired;
            return false;
        }
        self.degraded_samples = 0;
        self.state = CoolingSafetyState::CustomActive;
        true
    }

    pub fn observe(&mut self, observation: CoolingObservation) -> CoolingAction {
        if self.state == CoolingSafetyState::LockedOut
            || self.state == CoolingSafetyState::RecoveryFailed
        {
            return CoolingAction::None;
        }
        if !observation.custom_active {
            self.state = CoolingSafetyState::Unarmed;
            self.degraded_samples = 0;
            return CoolingAction::None;
        }

        let invalid_sample = !observation.identity_verified
            || observation.suspended
            || !observation.source_age_verified
            || observation
                .sample_age
                .is_none_or(|age| age > Duration::from_secs(3))
            || !observation.temperatures_available
            || !observation.fan_rpm_available;
        let stalled = observation.cooling_expected && observation.fan_stall_detected;

        if observation.terminal_temperature_reached
            || (observation.custom_active && !observation.identity_verified)
        {
            self.state = CoolingSafetyState::RecoveryRequired;
            return CoolingAction::RestoreFirmwareAuto;
        }
        if invalid_sample || stalled {
            self.degraded_samples = self.degraded_samples.saturating_add(1);
            self.state = CoolingSafetyState::MonitoringDegraded;
            if self.degraded_samples >= DEGRADED_SAMPLES_BEFORE_RECOVERY {
                self.state = CoolingSafetyState::RecoveryRequired;
                return CoolingAction::RestoreFirmwareAuto;
            }
            return CoolingAction::None;
        }

        self.degraded_samples = 0;
        self.state = CoolingSafetyState::CustomActive;
        CoolingAction::None
    }

    pub fn recovery_started(&mut self) {
        self.state = CoolingSafetyState::Recovering;
    }

    pub fn recovery_result(&mut self, auto_readback_verified: bool) {
        self.state = if auto_readback_verified {
            self.degraded_samples = 0;
            CoolingSafetyState::DriverReportedAuto
        } else {
            CoolingSafetyState::RecoveryFailed
        };
    }

    pub fn lock_out(&mut self) {
        self.state = CoolingSafetyState::LockedOut;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> CoolingObservation {
        CoolingObservation {
            custom_active: true,
            identity_verified: true,
            suspended: false,
            sample_age: Some(Duration::from_millis(500)),
            source_age_verified: true,
            temperatures_available: true,
            terminal_temperature_reached: false,
            fan_rpm_available: true,
            fan_stall_detected: false,
            cooling_expected: true,
        }
    }

    #[test]
    fn enters_custom_active_only_after_armed_supervision_and_readback() {
        let mut machine = CoolingSafetyMachine::default();
        assert_eq!(machine.state(), CoolingSafetyState::Unarmed);
        assert!(!machine.begin_apply(false));
        assert_eq!(machine.state(), CoolingSafetyState::ValidationRequired);
        machine.state = CoolingSafetyState::Unarmed;
        assert!(machine.begin_apply(true));
        assert!(!machine.confirm_active(false));
        assert_eq!(machine.state(), CoolingSafetyState::RecoveryRequired);
        machine.state = CoolingSafetyState::DriverReportedAuto;
        assert!(machine.begin_apply(true));
        assert!(machine.confirm_active(true));
        assert_eq!(machine.state(), CoolingSafetyState::CustomActive);
    }

    #[test]
    fn unarmed_state_does_not_claim_firmware_auto() {
        let mut machine = CoolingSafetyMachine::default();
        let mut idle = healthy();
        idle.custom_active = false;
        assert_eq!(machine.observe(idle), CoolingAction::None);
        assert_eq!(machine.state(), CoolingSafetyState::Unarmed);
        machine.recovery_result(true);
        assert_eq!(machine.state(), CoolingSafetyState::DriverReportedAuto);
    }

    #[test]
    fn successful_but_unageable_sensor_samples_degrade_and_recover() {
        let mut machine = CoolingSafetyMachine::with_state(CoolingSafetyState::CustomActive);
        let mut cached_success = healthy();
        cached_success.source_age_verified = false;
        for _ in 0..2 {
            assert_eq!(machine.observe(cached_success), CoolingAction::None);
            assert_eq!(machine.state(), CoolingSafetyState::MonitoringDegraded);
        }
        assert_eq!(
            machine.observe(cached_success),
            CoolingAction::RestoreFirmwareAuto
        );
        assert_eq!(machine.state(), CoolingSafetyState::RecoveryRequired);
    }

    #[test]
    fn restores_after_three_unreliable_samples_or_terminal_temperature() {
        let mut machine = CoolingSafetyMachine::with_state(CoolingSafetyState::CustomActive);
        let mut stale = healthy();
        stale.sample_age = Some(Duration::from_secs(4));
        for _ in 0..2 {
            assert_eq!(machine.observe(stale), CoolingAction::None);
            assert_eq!(machine.state(), CoolingSafetyState::MonitoringDegraded);
        }
        assert_eq!(machine.observe(stale), CoolingAction::RestoreFirmwareAuto);
        let mut hot = healthy();
        hot.terminal_temperature_reached = true;
        assert_eq!(machine.observe(hot), CoolingAction::RestoreFirmwareAuto);
    }

    #[test]
    fn unknown_active_hardware_identity_recovers_immediately() {
        let mut machine = CoolingSafetyMachine::with_state(CoolingSafetyState::CustomActive);
        let mut unknown = healthy();
        unknown.identity_verified = false;
        assert_eq!(machine.observe(unknown), CoolingAction::RestoreFirmwareAuto);
        assert_eq!(machine.state(), CoolingSafetyState::RecoveryRequired);
    }

    #[test]
    fn zero_rpm_is_allowed_when_cooling_is_not_expected() {
        let mut machine = CoolingSafetyMachine::with_state(CoolingSafetyState::CustomActive);
        let mut observation = healthy();
        observation.cooling_expected = false;
        observation.fan_stall_detected = false;
        assert_eq!(machine.observe(observation), CoolingAction::None);
        assert_eq!(machine.state(), CoolingSafetyState::CustomActive);
        assert!(!fan_stall_detected(
            Some(0),
            Some(500),
            Some(50.0),
            Some(80)
        ));
        assert!(fan_stall_detected(Some(0), Some(500), Some(80.0), Some(80)));
        assert!(!fan_stall_detected(None, Some(500), Some(80.0), Some(80)));
    }

    #[test]
    fn recovery_failure_locks_out_future_transitions() {
        let mut machine = CoolingSafetyMachine::with_state(CoolingSafetyState::RecoveryRequired);
        machine.recovery_started();
        machine.recovery_result(false);
        assert_eq!(machine.state(), CoolingSafetyState::RecoveryFailed);
        assert_eq!(machine.observe(healthy()), CoolingAction::None);
        machine.lock_out();
        assert_eq!(machine.state(), CoolingSafetyState::LockedOut);
    }
}
