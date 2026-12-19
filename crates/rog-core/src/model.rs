use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::thermal_diagnostics::ThermalDiagnosticEvent;
use crate::thermal_history::ThermalHistorySnapshot;
use crate::{RogError, RogResult, ValidationWarning};

/// Native Aura RGB writes remain disabled until a separately reviewed code
/// change follows supervised physical validation.
pub const NATIVE_AURA_RGB_WRITES_ENABLED: bool = false;
pub const NATIVE_AURA_WRITE_UNAVAILABLE_REASON: &str = "physical_validation_required";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerSource {
    Ac,
    Battery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatteryState {
    Unknown,
    Charging,
    Discharging,
    Empty,
    Full,
    PendingCharge,
    PendingDischarge,
    NotCharging,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatteryCapacityUnit {
    WattHours,
    MilliampHours,
}

impl BatteryCapacityUnit {
    pub const fn label(self) -> &'static str {
        match self {
            Self::WattHours => "Wh",
            Self::MilliampHours => "mAh",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BatteryCapacity {
    pub design: f32,
    pub full_charge: f32,
    pub unit: BatteryCapacityUnit,
}

impl BatteryCapacity {
    pub fn new(design: f32, full_charge: f32, unit: BatteryCapacityUnit) -> Option<Self> {
        (design.is_finite() && design > 0.0 && full_charge.is_finite() && full_charge > 0.0)
            .then_some(Self {
                design,
                full_charge,
                unit,
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopProcessMem {
    pub user: String,
    pub pid: u32,
    pub rss_bytes: u64,
    pub swap_bytes: u64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanTelemetry {
    #[serde(default)]
    pub stable_id: String,
    pub hwmon_device: String,
    pub hwmon_path: String,
    pub input_path: String,
    pub raw_label: Option<String>,
    pub display_label: String,
    pub rpm: Option<u32>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub sampled_at_ms: u64,
    #[serde(default)]
    pub freshness: String,
    #[serde(default)]
    pub telemetry_available: bool,
    #[serde(default)]
    pub telemetry_reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PerformanceProfile {
    Silent,
    Balanced,
    Turbo,
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuMode {
    Integrated,
    Hybrid,
    Dedicated,
    Other(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuSwitchState {
    #[default]
    Unknown,
    Ready,
    Pending,
    LogoutRequired,
    RebootRequired,
    Unsafe,
    Unavailable,
}

impl GpuSwitchState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Ready => "ready",
            Self::Pending => "pending",
            Self::LogoutRequired => "logout_required",
            Self::RebootRequired => "reboot_required",
            Self::Unsafe => "unsafe",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "ready" => Self::Ready,
            "pending" => Self::Pending,
            "logout_required" => Self::LogoutRequired,
            "reboot_required" => Self::RebootRequired,
            "unsafe" => Self::Unsafe,
            "unavailable" => Self::Unavailable,
            _ => Self::Unknown,
        }
    }

    pub fn blocks_new_switch(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::LogoutRequired | Self::RebootRequired | Self::Unsafe
        )
    }
}

pub const DEFAULT_BATTERY_LIMIT_MIN_PERCENT: u8 = 40;
pub const DEFAULT_BATTERY_LIMIT_MAX_PERCENT: u8 = 100;
/// Lowest charge limit accepted by the existing asusd contract and the
/// documented power-supply sysfs fallback.
pub const BATTERY_CHARGE_LIMIT_MIN_PERCENT: u8 = 20;
pub const BATTERY_CHARGE_LIMIT_MAX_PERCENT: u8 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryLimitPercent(pub u8);

impl BatteryLimitPercent {
    pub fn clamp(value: u8, min: u8, max: u8) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        Self(value.clamp(min, max))
    }

    pub fn clamp_default(value: u8) -> Self {
        Self::clamp(
            value,
            DEFAULT_BATTERY_LIMIT_MIN_PERCENT,
            DEFAULT_BATTERY_LIMIT_MAX_PERCENT,
        )
    }

    pub fn validate_control(self) -> RogResult<Self> {
        if (BATTERY_CHARGE_LIMIT_MIN_PERCENT..=BATTERY_CHARGE_LIMIT_MAX_PERCENT).contains(&self.0) {
            Ok(self)
        } else {
            Err(RogError::InvalidInput(format!(
                "battery limit {} is outside supported range {}..={}",
                self.0, BATTERY_CHARGE_LIMIT_MIN_PERCENT, BATTERY_CHARGE_LIMIT_MAX_PERCENT
            )))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanDomain {
    Cpu,
    Gpu,
    Mid,
    Other(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanMappingConfidence {
    #[default]
    Unknown,
    Heuristic,
    HardwareLabel,
}

impl FanMappingConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Heuristic => "heuristic",
            Self::HardwareLabel => "hardware_label",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "hardware_label" | "hardware-label" | "labelled" | "labeled" => Self::HardwareLabel,
            "heuristic" | "inferred" => Self::Heuristic,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanPoint {
    pub temp_c: u8,
    pub duty_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCurve {
    pub domain: FanDomain,
    pub points: Vec<FanPoint>,
}

/// A read-only snapshot of the curve currently exposed by a verified backend.
///
/// `raw_pwm` preserves the kernel ABI values so diagnostics never lose
/// information during the 0..=255 to percentage conversion.  Importing this
/// snapshot is a UI draft operation; it does not imply that the values are a
/// factory default or write anything back to hardware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCurveReadback {
    pub curve: FanCurve,
    pub raw_pwm: Vec<u8>,
    pub enable_mode: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanCurvePreset {
    Quiet,
    Balanced,
    Performance,
}

impl FanCurvePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Quiet => "Quiet",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }

    pub fn points(self) -> Vec<FanPoint> {
        let values = match self {
            Self::Quiet => [
                (35, 10),
                (45, 15),
                (55, 25),
                (65, 40),
                (75, 55),
                (85, 70),
                (90, 90),
                (95, 100),
            ],
            Self::Balanced => [
                (35, 15),
                (45, 25),
                (55, 35),
                (65, 50),
                (75, 70),
                (85, 90),
                (90, 100),
                (95, 100),
            ],
            Self::Performance => [
                (35, 30),
                (45, 40),
                (55, 50),
                (65, 60),
                (75, 75),
                (85, 85),
                (90, 95),
                (95, 100),
            ],
        };
        values
            .into_iter()
            .map(|(temp_c, duty_percent)| FanPoint {
                temp_c,
                duty_percent,
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FanWriteSupportState {
    #[default]
    ReadOnly,
    Unverified,
    Unsupported,
    VerifiedWrite,
}

impl FanWriteSupportState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Unverified => "unverified",
            Self::Unsupported => "unsupported",
            Self::VerifiedWrite => "verified_write",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FanWritePolicyDecision {
    pub state: FanWriteSupportState,
    pub reason: String,
    pub explanation: String,
    pub abi_detected: bool,
    pub curve_readable: bool,
    pub backend_writable: bool,
    pub helper_ready: bool,
    pub physical_validation_recorded: bool,
    pub custom_curve_authorized: bool,
    pub recovery_available: bool,
    pub minimum_duty_percent: Option<u8>,
    pub minimum_temperature_c: Option<u8>,
    pub maximum_temperature_c: Option<u8>,
    #[serde(default)]
    pub high_temperature_c: Option<u8>,
    #[serde(default)]
    pub high_temperature_minimum_duty_percent: Option<u8>,
    pub terminal_temperature_c: Option<u8>,
    #[serde(default)]
    pub terminal_duty_percent: Option<u8>,
    #[serde(default)]
    pub minimum_active_rpm: Option<u32>,
    #[serde(default)]
    pub sensor_minimum_temperature_c: Option<u8>,
    #[serde(default)]
    pub temperature_sensor_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanInfo {
    pub id: String,
    pub index: u32,
    pub label: String,
    #[serde(default)]
    pub mapping_confidence: FanMappingConfidence,
    pub current_rpm: Option<u32>,
    #[serde(default)]
    pub telemetry_source: String,
    #[serde(default)]
    pub sampled_at_ms: u64,
    #[serde(default)]
    pub freshness: String,
    #[serde(default)]
    pub telemetry_reason: String,
    pub min_rpm: Option<u32>,
    pub max_rpm: Option<u32>,
    pub current_percent: Option<u8>,
    #[serde(default)]
    pub rpm_readable: bool,
    #[serde(default)]
    pub pwm_endpoint_verified: bool,
    #[serde(default)]
    pub direct_write: bool,
    #[serde(default)]
    pub privileged_write: bool,
    #[serde(default)]
    pub authorization: String,
    #[serde(default)]
    pub access_state: String,
    pub controllable: bool,
    pub supports_manual_percent: bool,
    pub supports_manual_rpm_target: bool,
    pub supports_curve: bool,
    pub supports_auto: bool,
    #[serde(default)]
    pub fan_write_policy: FanWritePolicyDecision,
    #[serde(default)]
    pub curve_readback: Option<FanCurveReadback>,
    #[serde(default)]
    pub rollback_available: bool,
    pub backend: String,
    pub endpoints: Vec<String>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

/// Return true only when a routine ASUS Auto request can be satisfied as a
/// software no-op. This is deliberately based on the complete recognized
/// channel set and driver-reported mode; it does not claim live firmware
/// state. Emergency marker recovery must not use this predicate.
pub fn asus_auto_request_is_reported_noop(fans: &[FanInfo], target: Option<&str>) -> bool {
    const REQUIRED: [&str; 3] = ["asus-wmi:cpu", "asus-wmi:gpu", "asus-wmi:mid"];
    if target.is_some_and(|id| !REQUIRED.contains(&id)) {
        return false;
    }
    REQUIRED.iter().all(|required_id| {
        let mut matches = fans.iter().filter(|fan| fan.id == *required_id);
        let Some(fan) = matches.next() else {
            return false;
        };
        matches.next().is_none()
            && fan.backend == "asus-wmi-curve"
            && fan.mapping_confidence == FanMappingConfidence::HardwareLabel
            && fan.pwm_endpoint_verified
            && fan.supports_auto
            && fan
                .curve_readback
                .as_ref()
                .is_some_and(|readback| readback.enable_mode == 2)
    })
}

impl FanInfo {
    pub fn read_only_from_telemetry(index: u32, telemetry: &FanTelemetry) -> Self {
        Self {
            id: if telemetry.stable_id.is_empty() {
                format!("hwmon-fan-{index}")
            } else {
                telemetry.stable_id.clone()
            },
            index,
            label: telemetry.display_label.clone(),
            mapping_confidence: if telemetry.raw_label.is_some() {
                FanMappingConfidence::HardwareLabel
            } else {
                FanMappingConfidence::Unknown
            },
            current_rpm: telemetry.rpm,
            telemetry_source: telemetry.source.clone(),
            sampled_at_ms: telemetry.sampled_at_ms,
            freshness: telemetry.freshness.clone(),
            telemetry_reason: telemetry.telemetry_reason.clone(),
            min_rpm: None,
            max_rpm: None,
            current_percent: None,
            rpm_readable: telemetry.rpm.is_some(),
            pwm_endpoint_verified: false,
            direct_write: false,
            privileged_write: false,
            authorization: "not_required".to_string(),
            access_state: "telemetry_only".to_string(),
            controllable: false,
            supports_manual_percent: false,
            supports_manual_rpm_target: false,
            supports_curve: false,
            supports_auto: false,
            fan_write_policy: FanWritePolicyDecision::default(),
            curve_readback: None,
            rollback_available: false,
            backend: "hwmon-read-only".to_string(),
            endpoints: vec![telemetry.input_path.clone()],
            notes: Vec::new(),
            warnings: vec![
                "RPM telemetry is available, but no writable fan-control endpoint was detected."
                    .to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanControlMode {
    Auto,
    ManualPercent,
    ManualRpmTarget,
    Curve,
    FullSpeedBoost,
    Unsupported,
    ReadOnly,
}

impl FanControlMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ManualPercent => "manual_percent",
            Self::ManualRpmTarget => "manual_rpm_target",
            Self::Curve => "curve",
            Self::FullSpeedBoost => "full_speed_boost",
            Self::Unsupported => "unsupported",
            Self::ReadOnly => "read_only",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "bios" | "bios_default" => Self::Auto,
            "manual_percent" | "manual" | "percent" => Self::ManualPercent,
            "manual_rpm_target" | "rpm" | "rpm_target" => Self::ManualRpmTarget,
            "curve" => Self::Curve,
            "full_speed_boost" | "boost" | "max" => Self::FullSpeedBoost,
            "read_only" | "readonly" => Self::ReadOnly,
            _ => Self::Unsupported,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCaps {
    pub has_fan_reading: bool,
    pub has_fan_curves: bool,
    #[serde(default)]
    pub fan_curve_readable: bool,
    #[serde(default)]
    pub fan_curve_writable: bool,
    #[serde(default)]
    pub fan_write_policy: FanWritePolicyDecision,
    pub has_fan_manual_percent: bool,
    pub has_fan_manual_rpm_target: bool,
    pub has_individual_fan_control: bool,
    pub has_fan_sync_control: bool,
    pub has_fan_boost: bool,
    pub fan_count: u32,
    #[serde(default)]
    pub fan_mapping_confidence: FanMappingConfidence,
    pub fan_backend: String,
    pub endpoints: Vec<String>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

impl FanCaps {
    pub fn from_fans(fans: &[FanInfo]) -> Self {
        let controllable_count = fans.iter().filter(|fan| fan.controllable).count();
        let has_fan_manual_percent = fans.iter().any(|fan| fan.supports_manual_percent);
        let has_fan_manual_rpm_target = fans.iter().any(|fan| fan.supports_manual_rpm_target);
        let has_fan_curves = fans
            .iter()
            .any(|fan| fan.fan_write_policy.abi_detected || fan.curve_readback.is_some());
        let has_fan_reading = fans.iter().any(|fan| fan.current_rpm.is_some());
        let fan_mapping_confidence = if fans.is_empty()
            || fans
                .iter()
                .any(|fan| fan.mapping_confidence == FanMappingConfidence::Unknown)
        {
            FanMappingConfidence::Unknown
        } else if fans
            .iter()
            .all(|fan| fan.mapping_confidence == FanMappingConfidence::HardwareLabel)
        {
            FanMappingConfidence::HardwareLabel
        } else {
            FanMappingConfidence::Heuristic
        };
        let fan_backend = if fans.is_empty() {
            "unsupported".to_string()
        } else if has_fan_curves && fans.iter().any(|fan| fan.backend.contains("asusd")) {
            "asusd".to_string()
        } else if controllable_count > 0 {
            "hwmon".to_string()
        } else {
            "read-only".to_string()
        };
        let mut endpoints = Vec::new();
        let mut notes = Vec::new();
        let mut warnings = Vec::new();
        for fan in fans {
            endpoints.extend(fan.endpoints.clone());
            notes.extend(fan.notes.clone());
            warnings.extend(fan.warnings.clone());
        }
        endpoints.sort();
        endpoints.dedup();
        notes.sort();
        notes.dedup();
        warnings.sort();
        warnings.dedup();

        let fan_write_policy = fans
            .iter()
            .map(|fan| fan.fan_write_policy.clone())
            .max_by_key(|decision| match decision.state {
                FanWriteSupportState::VerifiedWrite => 3,
                FanWriteSupportState::Unverified => 2,
                FanWriteSupportState::ReadOnly => 1,
                FanWriteSupportState::Unsupported => 0,
            })
            .unwrap_or_default();

        Self {
            has_fan_reading,
            has_fan_curves,
            fan_curve_readable: fans
                .iter()
                .any(|fan| fan.fan_write_policy.curve_readable || fan.curve_readback.is_some()),
            fan_curve_writable: fans.iter().any(|fan| {
                fan.fan_write_policy.custom_curve_authorized
                    && fan.supports_curve
                    && fan.controllable
            }),
            fan_write_policy,
            has_fan_manual_percent,
            has_fan_manual_rpm_target,
            has_individual_fan_control: controllable_count > 0,
            // The current daemon sync route applies only to manual-percent
            // requests. Multiple curve-capable channels alone do not make
            // synchronized curve application operational.
            has_fan_sync_control: controllable_count > 1 && has_fan_manual_percent,
            has_fan_boost: has_fan_manual_percent,
            fan_count: fans.len() as u32,
            fan_mapping_confidence,
            fan_backend,
            endpoints,
            notes,
            warnings,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanState {
    pub fans: Vec<FanInfo>,
    pub caps: FanCaps,
    pub mode: FanControlMode,
    pub sync_enabled: bool,
    pub last_action: Option<String>,
    pub active_boost_fan_id: Option<String>,
    pub active_boost_until_ms: Option<u64>,
    pub active_curve_summary: Option<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub guardian_status: Option<crate::FanGuardianStatus>,
}

impl FanState {
    pub fn from_fans(fans: Vec<FanInfo>) -> Self {
        let caps = FanCaps::from_fans(&fans);
        let mode = if fans.is_empty() {
            FanControlMode::Unsupported
        } else if caps.has_individual_fan_control {
            FanControlMode::Auto
        } else {
            FanControlMode::ReadOnly
        };
        Self {
            fans,
            caps,
            mode,
            sync_enabled: false,
            last_action: None,
            active_boost_fan_id: None,
            active_boost_until_ms: None,
            active_curve_summary: None,
            warnings: Vec::new(),
            guardian_status: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanControlRequest {
    pub fan_id: String,
    pub mode: FanControlMode,
    pub speed_percent: Option<u8>,
    pub rpm_target: Option<u32>,
    pub curve: Option<FanCurve>,
    pub duration_seconds: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafeFloor {
    pub temp_c: u8,
    pub min_duty_percent: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanCurvePolicy {
    pub temp_min_c: u8,
    pub temp_max_c: u8,
    pub duty_min_percent: u8,
    pub duty_max_percent: u8,
    pub enforce_monotonic: bool,
    pub safe_floor: Option<SafeFloor>,
    /// Exact number of points required by a verified backend ABI, when known.
    pub exact_point_count: Option<usize>,
    /// Require an explicit high-temperature endpoint before a curve may be
    /// sent to a hardware write route. Read-only factory curves may use a
    /// firmware-specific endpoint.
    pub require_terminal_coverage: bool,
    pub terminal_temp_c: u8,
    /// Minimum duty at the terminal point when the exact hardware policy supplies one.
    pub terminal_duty_percent: Option<u8>,
}

impl Default for FanCurvePolicy {
    fn default() -> Self {
        Self {
            temp_min_c: 30,
            temp_max_c: 100,
            duty_min_percent: 0,
            duty_max_percent: 100,
            enforce_monotonic: true,
            safe_floor: None,
            exact_point_count: None,
            require_terminal_coverage: false,
            terminal_temp_c: 95,
            terminal_duty_percent: None,
        }
    }
}

impl FanCurvePolicy {
    /// ABI shape and terminal coverage for ASUS WMI curve drafts. Physical
    /// writes also require `verified_asus_write_for` and the exact hardware record.
    pub fn verified_asus_write() -> Self {
        Self {
            exact_point_count: Some(8),
            require_terminal_coverage: true,
            terminal_temp_c: 95,
            ..Self::default()
        }
    }

    pub fn verified_asus_write_for(decision: &FanWritePolicyDecision) -> RogResult<Self> {
        if decision.state != FanWriteSupportState::VerifiedWrite
            || !decision.physical_validation_recorded
        {
            return Err(RogError::NotSupported(
                "fan curve has no approved physical-validation envelope".to_string(),
            ));
        }
        let mut policy = Self::verified_asus_write();
        policy.duty_min_percent = decision.minimum_duty_percent.ok_or_else(|| {
            RogError::NotSupported("fan validation record has no minimum duty".to_string())
        })?;
        policy.temp_min_c = decision.minimum_temperature_c.ok_or_else(|| {
            RogError::NotSupported("fan validation record has no minimum temperature".to_string())
        })?;
        policy.temp_max_c = decision.maximum_temperature_c.ok_or_else(|| {
            RogError::NotSupported("fan validation record has no maximum temperature".to_string())
        })?;
        let floor = SafeFloor {
            temp_c: decision.high_temperature_c.ok_or_else(|| {
                RogError::NotSupported(
                    "fan validation record has no high-temperature floor".to_string(),
                )
            })?,
            min_duty_percent: decision
                .high_temperature_minimum_duty_percent
                .ok_or_else(|| {
                    RogError::NotSupported(
                        "fan validation record has no high-temperature duty".to_string(),
                    )
                })?,
        };
        policy.safe_floor = Some(floor);
        policy.terminal_temp_c = decision.terminal_temperature_c.ok_or_else(|| {
            RogError::NotSupported("fan validation record has no terminal temperature".to_string())
        })?;
        let terminal_duty = decision.terminal_duty_percent.ok_or_else(|| {
            RogError::NotSupported("fan validation record has no terminal duty".to_string())
        })?;
        policy.terminal_duty_percent = Some(terminal_duty);
        if !(1..=100).contains(&policy.duty_min_percent)
            || policy.temp_min_c >= floor.temp_c
            || floor.temp_c > policy.terminal_temp_c
            || policy.terminal_temp_c > policy.temp_max_c
            || policy.temp_max_c > 100
            || !(1..=100).contains(&floor.min_duty_percent)
            || floor.min_duty_percent < policy.duty_min_percent
            || !(1..=100).contains(&terminal_duty)
            || terminal_duty < floor.min_duty_percent
        {
            return Err(RogError::NotSupported(
                "fan validation record has an inconsistent cooling envelope".to_string(),
            ));
        }
        Ok(policy)
    }
}

impl FanCurve {
    /// Validate + sanitize in-place (clamps, sorts, monotonic fix, safe floor).
    ///
    /// Returns warnings describing any corrections.
    pub fn sanitize(&mut self, policy: FanCurvePolicy) -> RogResult<Vec<ValidationWarning>> {
        if self.points.is_empty() {
            return Err(RogError::InvalidInput(
                "fan curve must have at least 1 point".to_string(),
            ));
        }

        let mut warnings = Vec::new();

        // Clamp.
        for p in &mut self.points {
            let orig = *p;
            p.temp_c = p.temp_c.clamp(policy.temp_min_c, policy.temp_max_c);
            p.duty_percent = p
                .duty_percent
                .clamp(policy.duty_min_percent, policy.duty_max_percent);
            if *p != orig {
                warnings.push(ValidationWarning::new(
                    "clamp",
                    format!(
                        "Clamped point from ({}C, {}%) to ({}C, {}%).",
                        orig.temp_c, orig.duty_percent, p.temp_c, p.duty_percent
                    ),
                ));
            }
        }

        // Sort by temperature.
        let mut sorted = self.points.clone();
        sorted.sort_by_key(|p| p.temp_c);
        if sorted != self.points {
            self.points = sorted;
            warnings.push(ValidationWarning::new(
                "sort",
                "Sorted fan curve points by temperature.",
            ));
        }

        // Deduplicate identical temps (keep the highest duty).
        let mut deduped: Vec<FanPoint> = Vec::with_capacity(self.points.len());
        for p in self.points.drain(..) {
            if let Some(last) = deduped.last_mut() {
                if last.temp_c == p.temp_c {
                    if p.duty_percent > last.duty_percent {
                        last.duty_percent = p.duty_percent;
                    }
                    warnings.push(ValidationWarning::new(
                        "dedup",
                        format!("Merged duplicate temperature point at {}C.", p.temp_c),
                    ));
                    continue;
                }
            }
            deduped.push(p);
        }
        self.points = deduped;

        // Safe floor.
        if let Some(floor) = policy.safe_floor {
            for p in &mut self.points {
                if p.temp_c >= floor.temp_c && p.duty_percent < floor.min_duty_percent {
                    let old = p.duty_percent;
                    p.duty_percent = floor.min_duty_percent;
                    warnings.push(ValidationWarning::new(
                        "safe_floor",
                        format!(
                            "Raised duty at {}C from {}% to safe floor {}%.",
                            p.temp_c, old, floor.min_duty_percent
                        ),
                    ));
                }
            }
        }

        // Monotonic duty.
        if policy.enforce_monotonic && self.points.len() >= 2 {
            let mut last = self.points[0].duty_percent;
            for p in &mut self.points[1..] {
                if p.duty_percent < last {
                    let old = p.duty_percent;
                    p.duty_percent = last;
                    warnings.push(ValidationWarning::new(
                        "monotonic",
                        format!(
                            "Adjusted duty at {}C from {}% to {}% to keep monotonic curve.",
                            p.temp_c, old, p.duty_percent
                        ),
                    ));
                }
                last = p.duty_percent;
            }
        }

        Ok(warnings)
    }

    pub fn validate_safe(&self, policy: FanCurvePolicy) -> RogResult<()> {
        validate_fan_curve_points(&self.points, policy)
    }
}

pub fn validate_fan_percent(percent: u8) -> RogResult<()> {
    if percent <= 100 {
        Ok(())
    } else {
        Err(RogError::InvalidInput(format!(
            "fan speed percent {percent} is outside 0..=100"
        )))
    }
}

pub fn validate_fan_id_exists(fan_id: &str, fans: &[FanInfo]) -> RogResult<()> {
    if fan_id.trim().is_empty() {
        return Ok(());
    }
    if fans.iter().any(|fan| fan.id == fan_id) {
        Ok(())
    } else {
        Err(RogError::InvalidInput(format!("unknown fan id '{fan_id}'")))
    }
}

pub fn validate_fan_curve_points(points: &[FanPoint], policy: FanCurvePolicy) -> RogResult<()> {
    if points.is_empty() {
        return Err(RogError::InvalidInput(
            "fan curve must not be empty".to_string(),
        ));
    }
    if let Some(expected) = policy.exact_point_count {
        if points.len() != expected {
            return Err(RogError::InvalidInput(format!(
                "fan curve requires exactly {expected} points for this backend"
            )));
        }
    }

    let mut last_temp = None;
    let mut last_duty = None;
    for point in points {
        if point.temp_c < policy.temp_min_c || point.temp_c > policy.temp_max_c {
            return Err(RogError::InvalidInput(format!(
                "fan curve temperature {}C is outside {}..={}C",
                point.temp_c, policy.temp_min_c, policy.temp_max_c
            )));
        }
        if point.duty_percent < policy.duty_min_percent
            || point.duty_percent > policy.duty_max_percent
        {
            return Err(RogError::InvalidInput(format!(
                "fan curve speed {}% is outside {}..={}%",
                point.duty_percent, policy.duty_min_percent, policy.duty_max_percent
            )));
        }
        if let Some(prev_temp) = last_temp {
            if point.temp_c <= prev_temp {
                return Err(RogError::InvalidInput(
                    "fan curve temperature points must be strictly increasing".to_string(),
                ));
            }
        }
        if policy.enforce_monotonic {
            if let Some(prev_duty) = last_duty {
                if point.duty_percent < prev_duty {
                    return Err(RogError::InvalidInput(
                        "fan curve speed percentages must be non-decreasing".to_string(),
                    ));
                }
            }
        }
        if let Some(floor) = policy.safe_floor {
            if point.temp_c >= floor.temp_c && point.duty_percent < floor.min_duty_percent {
                return Err(RogError::InvalidInput(format!(
                    "fan curve duty at {}C is below the validated {}% floor",
                    point.temp_c, floor.min_duty_percent
                )));
            }
        }
        if policy.require_terminal_coverage
            && point.temp_c >= policy.terminal_temp_c
            && policy
                .terminal_duty_percent
                .is_some_and(|minimum| point.duty_percent < minimum)
        {
            return Err(RogError::InvalidInput(format!(
                "fan curve terminal duty is below the validated {}% requirement",
                policy.terminal_duty_percent.unwrap_or_default()
            )));
        }
        last_temp = Some(point.temp_c);
        last_duty = Some(point.duty_percent);
    }
    if policy.require_terminal_coverage
        && last_temp.is_none_or(|temp| temp < policy.terminal_temp_c)
    {
        return Err(RogError::InvalidInput(format!(
            "fan curve must include a terminal point at or above {}C before hardware writes",
            policy.terminal_temp_c
        )));
    }
    Ok(())
}

pub fn validate_fan_request(request: &FanControlRequest, fans: &[FanInfo]) -> RogResult<()> {
    validate_fan_id_exists(&request.fan_id, fans)?;
    let selected: Vec<&FanInfo> = if request.fan_id.trim().is_empty() {
        fans.iter().collect()
    } else {
        fans.iter().filter(|fan| fan.id == request.fan_id).collect()
    };

    match request.mode {
        FanControlMode::Auto => {
            if selected.iter().any(|fan| !fan.supports_auto) {
                return Err(RogError::NotSupported(
                    "one or more selected fans do not expose Auto/BIOS restore".to_string(),
                ));
            }
        }
        FanControlMode::ManualPercent | FanControlMode::FullSpeedBoost => {
            let percent = request.speed_percent.ok_or_else(|| {
                RogError::InvalidInput("manual fan control requires speed_percent".to_string())
            })?;
            validate_fan_percent(percent)?;
            if selected.iter().any(|fan| !fan.supports_manual_percent) {
                return Err(RogError::NotSupported(
                    "one or more selected fans do not support manual percentage control"
                        .to_string(),
                ));
            }
            if matches!(request.mode, FanControlMode::FullSpeedBoost)
                && request.duration_seconds.unwrap_or(0) == 0
            {
                return Err(RogError::InvalidInput(
                    "full-speed boost must be time-limited".to_string(),
                ));
            }
        }
        FanControlMode::ManualRpmTarget => {
            let rpm = request.rpm_target.ok_or_else(|| {
                RogError::InvalidInput("RPM target mode requires rpm_target".to_string())
            })?;
            if rpm == 0 {
                return Err(RogError::InvalidInput(
                    "RPM target must be greater than zero".to_string(),
                ));
            }
            if selected.iter().any(|fan| !fan.supports_manual_rpm_target) {
                return Err(RogError::NotSupported(
                    "one or more selected fans do not support RPM target control".to_string(),
                ));
            }
        }
        FanControlMode::Curve => {
            let curve = request.curve.as_ref().ok_or_else(|| {
                RogError::InvalidInput("curve mode requires a fan curve".to_string())
            })?;
            curve.validate_safe(FanCurvePolicy::default())?;
            if selected.iter().any(|fan| !fan.supports_curve) {
                return Err(RogError::NotSupported(
                    "one or more selected fans do not support fan curves".to_string(),
                ));
            }
        }
        FanControlMode::Unsupported | FanControlMode::ReadOnly => {
            return Err(RogError::NotSupported(
                "selected fan mode is not writable".to_string(),
            ));
        }
    }

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightingMode {
    Off,
    Static,
    Breathe,
    RainbowCycle,
    RainbowWave,
    Rainbow,
    Strobe,
    Pulse,
    Wave,
    Other(String),
}

impl LightingMode {
    pub fn parse_label(value: &str) -> Option<Self> {
        let key = normalize_lighting_word(value);
        match key.as_str() {
            "off" | "none" => Some(Self::Off),
            "static" | "steady" | "constant" => Some(Self::Static),
            "breathe" | "breathing" | "breath" => Some(Self::Breathe),
            "rainbowcycle" | "colourcycle" | "colorcycle" => Some(Self::RainbowCycle),
            "rainbowwave" => Some(Self::RainbowWave),
            "strobe" | "strobing" | "flash" | "flashing" => Some(Self::Strobe),
            "rainbow" => Some(Self::Rainbow),
            "pulse" | "pulsing" => Some(Self::Pulse),
            "wave" | "colourwave" | "colorwave" => Some(Self::Wave),
            _ => None,
        }
    }

    pub fn from_backend_label(value: &str) -> Self {
        Self::parse_label(value).unwrap_or_else(|| Self::Other(value.trim().to_string()))
    }

    pub fn label(&self) -> String {
        match self {
            Self::Off => "Off".to_string(),
            Self::Static => "Static".to_string(),
            Self::Breathe => "Breathe".to_string(),
            Self::RainbowCycle => "Rainbow Cycle".to_string(),
            Self::RainbowWave => "Rainbow Wave".to_string(),
            Self::Rainbow => "Rainbow".to_string(),
            Self::Strobe => "Strobe".to_string(),
            Self::Pulse => "Pulse".to_string(),
            Self::Wave => "Wave".to_string(),
            Self::Other(value) => value.clone(),
        }
    }

    pub fn same_user_mode(&self, other: &Self) -> bool {
        normalize_lighting_word(&self.label()) == normalize_lighting_word(&other.label())
    }
}

/// The selected lighting implementation, separate from the legacy display string.
///
/// `Other` lets dictionary/JSON clients preserve a future backend label without
/// treating it as one of the contracts known by this version.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum LightingBackendKind {
    #[default]
    None,
    AsusdAura,
    NativeAuraHid,
    SysfsLed,
    Other(String),
}

impl LightingBackendKind {
    pub fn from_backend_label(value: &str) -> Self {
        match normalize_lighting_word(value).as_str() {
            "" | "none" | "unavailable" => Self::None,
            "asusdaura" | "asusd" => Self::AsusdAura,
            "nativeaurahid" | "aurahid" => Self::NativeAuraHid,
            "sysfsled" | "sysfs" => Self::SysfsLed,
            _ => Self::Other(value.trim().to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "none",
            Self::AsusdAura => "asusd-aura",
            Self::NativeAuraHid => "native-aura-hid",
            Self::SysfsLed => "sysfs-led",
            Self::Other(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightingZone {
    All,
    Keyboard,
    KeyboardZone(u8),
    Lightbar,
    LightbarLeft,
    LightbarCenter,
    LightbarRight,
    RearGlow,
    Lid,
    RogLogo,
    Logo,
    Other(String),
}

impl LightingZone {
    pub fn from_backend_label(value: &str) -> Self {
        let trimmed = value.trim();
        let key = normalize_lighting_word(trimmed);
        match key.as_str() {
            "all" | "allzones" => Self::All,
            "keyboard" => Self::Keyboard,
            "lightbar" => Self::Lightbar,
            "lightbarleft" => Self::LightbarLeft,
            "lightbarcentre" | "lightbarcenter" => Self::LightbarCenter,
            "lightbarright" => Self::LightbarRight,
            "rearglow" => Self::RearGlow,
            "lid" => Self::Lid,
            "roglogo" => Self::RogLogo,
            "logo" => Self::Logo,
            _ => key
                .strip_prefix("keyboardzone")
                .and_then(|zone| zone.parse::<u8>().ok())
                .map(Self::KeyboardZone)
                .unwrap_or_else(|| Self::Other(trimmed.to_string())),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::All => "All".to_string(),
            Self::Keyboard => "Keyboard".to_string(),
            Self::KeyboardZone(zone) => format!("Keyboard Zone {zone}"),
            Self::Lightbar => "Lightbar".to_string(),
            Self::LightbarLeft => "Lightbar Left".to_string(),
            Self::LightbarCenter => "Lightbar Centre".to_string(),
            Self::LightbarRight => "Lightbar Right".to_string(),
            Self::RearGlow => "Rear Glow".to_string(),
            Self::Lid => "Lid".to_string(),
            Self::RogLogo => "ROG Logo".to_string(),
            Self::Logo => "Logo".to_string(),
            Self::Other(value) => value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightingSpeed {
    Slow,
    Medium,
    Fast,
    Other(String),
}

impl LightingSpeed {
    pub fn from_backend_label(value: &str) -> Self {
        match normalize_lighting_word(value).as_str() {
            "slow" | "low" => Self::Slow,
            "medium" | "med" | "normal" => Self::Medium,
            "fast" | "high" => Self::Fast,
            _ => Self::Other(value.trim().to_string()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Slow => "Slow".to_string(),
            Self::Medium => "Medium".to_string(),
            Self::Fast => "Fast".to_string(),
            Self::Other(value) => value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LightingDirection {
    Right,
    Left,
    Up,
    Down,
    Clockwise,
    CounterClockwise,
    Other(String),
}

impl LightingDirection {
    pub fn from_backend_label(value: &str) -> Self {
        match normalize_lighting_word(value).as_str() {
            "right" => Self::Right,
            "left" => Self::Left,
            "up" => Self::Up,
            "down" => Self::Down,
            "clockwise" => Self::Clockwise,
            "counterclockwise" | "anticlockwise" => Self::CounterClockwise,
            _ => Self::Other(value.trim().to_string()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Right => "Right".to_string(),
            Self::Left => "Left".to_string(),
            Self::Up => "Up".to_string(),
            Self::Down => "Down".to_string(),
            Self::Clockwise => "Clockwise".to_string(),
            Self::CounterClockwise => "Counter-clockwise".to_string(),
            Self::Other(value) => value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LightingCaps {
    #[serde(default)]
    pub backend: LightingBackendKind,
    #[serde(default)]
    pub supports_brightness: bool,
    #[serde(default)]
    pub max_brightness: Option<u32>,
    #[serde(default)]
    pub supports_rgb: bool,
    #[serde(default)]
    pub supports_argb: bool,
    #[serde(default)]
    pub supports_zones: bool,
    #[serde(default)]
    pub supports_per_key: bool,
    #[serde(default)]
    pub supported_modes: Vec<LightingMode>,
    #[serde(default)]
    pub supported_speeds: Vec<LightingSpeed>,
    #[serde(default)]
    pub supported_directions: Vec<LightingDirection>,
    #[serde(default)]
    pub zones: Vec<LightingZone>,
    #[serde(default)]
    pub modes_requiring_primary_rgb: Vec<LightingMode>,
    #[serde(default)]
    pub modes_supporting_secondary_rgb: Vec<LightingMode>,
    #[serde(default)]
    pub modes_supporting_speed: Vec<LightingMode>,
    #[serde(default)]
    pub modes_supporting_direction: Vec<LightingMode>,
    #[serde(default)]
    pub writable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingApplyRequest {
    pub mode: LightingMode,
    #[serde(default)]
    pub primary_rgb: Option<RgbColor>,
    #[serde(default)]
    pub secondary_rgb: Option<RgbColor>,
    #[serde(default)]
    pub brightness: Option<u32>,
    #[serde(default)]
    pub speed: Option<LightingSpeed>,
    #[serde(default)]
    pub direction: Option<LightingDirection>,
    #[serde(default)]
    pub zone: Option<LightingZone>,
    #[serde(default)]
    pub apply_to_all: bool,
}

impl LightingApplyRequest {
    pub fn validate_against(&self, caps: &LightingCaps) -> RogResult<()> {
        if !caps.writable {
            return Err(RogError::NotSupported(
                "the selected lighting backend is not writable".to_string(),
            ));
        }
        if !mode_list_contains(&caps.supported_modes, &self.mode) {
            return Err(RogError::NotSupported(format!(
                "lighting mode '{}' is not supported by the selected backend",
                self.mode.label()
            )));
        }

        if mode_list_contains(&caps.modes_requiring_primary_rgb, &self.mode)
            && self.primary_rgb.is_none()
        {
            return Err(RogError::InvalidInput(format!(
                "lighting mode '{}' requires a primary RGB colour",
                self.mode.label()
            )));
        }
        if (self.primary_rgb.is_some() || self.secondary_rgb.is_some()) && !caps.supports_rgb {
            return Err(RogError::NotSupported(
                "the selected lighting backend does not support RGB colour".to_string(),
            ));
        }
        if self.secondary_rgb.is_some()
            && !mode_list_contains(&caps.modes_supporting_secondary_rgb, &self.mode)
        {
            return Err(RogError::NotSupported(format!(
                "a secondary colour is not supported for lighting mode '{}'",
                self.mode.label()
            )));
        }

        if let Some(brightness) = self.brightness {
            if !caps.supports_brightness {
                return Err(RogError::NotSupported(
                    "the selected lighting backend does not support brightness".to_string(),
                ));
            }
            if let Some(max_brightness) = caps.max_brightness {
                if brightness > max_brightness {
                    return Err(RogError::InvalidInput(format!(
                        "brightness {brightness} exceeds the backend maximum {max_brightness}"
                    )));
                }
            }
        }

        if let Some(speed) = &self.speed {
            if !mode_list_contains(&caps.modes_supporting_speed, &self.mode) {
                return Err(RogError::NotSupported(format!(
                    "speed is not supported for lighting mode '{}'",
                    self.mode.label()
                )));
            }
            if !caps.supported_speeds.contains(speed) {
                return Err(RogError::NotSupported(format!(
                    "lighting speed '{}' is not supported by the selected backend",
                    speed.label()
                )));
            }
        }

        if let Some(direction) = &self.direction {
            if !mode_list_contains(&caps.modes_supporting_direction, &self.mode) {
                return Err(RogError::NotSupported(format!(
                    "direction is not supported for lighting mode '{}'",
                    self.mode.label()
                )));
            }
            if !caps.supported_directions.contains(direction) {
                return Err(RogError::NotSupported(format!(
                    "lighting direction '{}' is not supported by the selected backend",
                    direction.label()
                )));
            }
        }

        if let Some(zone) = &self.zone {
            if !caps.supports_zones || !caps.zones.contains(zone) {
                return Err(RogError::NotSupported(format!(
                    "lighting zone '{}' is not supported by the selected backend",
                    zone.label()
                )));
            }
        }
        if self.apply_to_all && !caps.supports_zones {
            return Err(RogError::NotSupported(
                "apply-to-all requires a backend with verified lighting zones".to_string(),
            ));
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightingApplyOutcome {
    Verified,
    AcceptedNoReadback,
    Failed(String),
    Other(String),
}

fn mode_list_contains(modes: &[LightingMode], requested: &LightingMode) -> bool {
    modes.iter().any(|mode| mode.same_user_mode(requested))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn parse_hex(value: &str) -> RogResult<Self> {
        let value = value.trim();
        let value = value.strip_prefix('#').unwrap_or(value);
        if value.len() != 6 || !value.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(RogError::InvalidInput(format!(
                "RGB colour '{value}' must be in #RRGGBB format"
            )));
        }

        let r = parse_hex_byte(&value[0..2])?;
        let g = parse_hex_byte(&value[2..4])?;
        let b = parse_hex_byte(&value[4..6])?;
        Ok(Self { r, g, b })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingState {
    pub backend: String,
    #[serde(default)]
    pub backend_kind: LightingBackendKind,
    #[serde(default)]
    pub capabilities: LightingCaps,
    pub device: String,
    pub brightness: Option<u32>,
    pub max_brightness: Option<u32>,
    pub mode: Option<LightingMode>,
    #[serde(default)]
    pub supports_brightness: bool,
    #[serde(default)]
    pub supports_modes: bool,
    pub supported_modes: Vec<LightingMode>,
    pub supports_rgb: bool,
    pub rgb: Option<RgbColor>,
    #[serde(default)]
    pub secondary_rgb: Option<RgbColor>,
    #[serde(default)]
    pub supports_speed: bool,
    #[serde(default)]
    pub supported_speeds: Vec<String>,
    #[serde(default)]
    pub speed: Option<LightingSpeed>,
    #[serde(default)]
    pub direction: Option<LightingDirection>,
    #[serde(default)]
    pub supported_zones: Vec<String>,
    #[serde(default)]
    pub active_zone: Option<LightingZone>,
    pub writable: bool,
    #[serde(default)]
    pub direct_writable: bool,
    #[serde(default)]
    pub privileged_writable: bool,
    #[serde(default)]
    pub authorization_required: bool,
    #[serde(default)]
    pub authorization: String,
    #[serde(default)]
    pub fallback_reason: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_apply_outcome: Option<LightingApplyOutcome>,
}

/// Privacy-conscious HID metadata suitable for diagnostics output.
///
/// It intentionally excludes USB serial numbers and full physical/sysfs paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LightingHidDeviceDiagnostics {
    pub hidraw_name: String,
    #[serde(default)]
    pub canonical_device_identity: Option<String>,
    pub vendor_id: Option<String>,
    pub product_id: Option<String>,
    pub interface_number: Option<String>,
    pub manufacturer: Option<String>,
    pub product_name: Option<String>,
    pub driver: Option<String>,
    pub report_descriptor_sha256: Option<String>,
    #[serde(default)]
    pub report_descriptor_bytes: Option<u32>,
    pub output_report_payload_bytes: Option<u32>,
    pub output_report_total_bytes: Option<u32>,
    pub device_node_mode: Option<u32>,
    pub physical_path_sha256: Option<String>,
    pub protocol_family: Option<String>,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub rejection_reasons: Vec<String>,
}

impl LightingState {
    pub fn mode_label(&self) -> Option<String> {
        self.mode.as_ref().map(LightingMode::label)
    }

    pub fn supported_mode_labels(&self) -> Vec<String> {
        self.supported_modes
            .iter()
            .map(LightingMode::label)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingDiagnostics {
    #[serde(default)]
    pub selected_backend_kind: LightingBackendKind,
    #[serde(default)]
    pub capabilities: LightingCaps,
    #[serde(default)]
    pub supports_argb: bool,
    #[serde(default)]
    pub supports_zones: bool,
    #[serde(default)]
    pub supports_per_key: bool,
    pub keyboard_backlight_detected: bool,
    pub keyboard_backlight_backend: Option<String>,
    pub keyboard_backlight_device: Option<String>,
    pub keyboard_backlight_path: Option<String>,
    pub keyboard_backlight_brightness_path: Option<String>,
    pub keyboard_backlight_current_brightness: Option<u32>,
    pub keyboard_backlight_max_brightness: Option<u32>,
    pub keyboard_backlight_readable: bool,
    pub keyboard_backlight_writable: bool,
    pub keyboard_backlight_direct_writable: bool,
    pub keyboard_backlight_privileged_writable: bool,
    pub keyboard_backlight_authorization_required: bool,
    pub keyboard_backlight_authorization: String,

    pub supports_brightness: bool,
    pub supports_modes: bool,
    pub supported_modes: Vec<String>,
    pub active_mode: Option<String>,
    pub supports_speed: bool,
    pub supported_speeds: Vec<String>,
    pub supported_zones: Vec<String>,

    pub supports_rgb: bool,
    pub rgb_backend_detected: bool,
    pub rgb_backend_name: Option<String>,
    pub rgb_current_hex: Option<String>,

    pub asusd_service_detected: bool,
    pub asusd_service_name: Option<String>,
    pub asusd_services_checked: Vec<String>,
    pub asusd_object_paths_checked: Vec<String>,
    pub asusd_interfaces_detected: Vec<String>,
    pub asusd_aura_interface_detected: bool,
    pub asusd_keyboard_interface_detected: bool,
    pub asusd_potential_aura_interfaces: Vec<String>,
    pub asusd_rgb_methods_detected: Vec<String>,
    pub asusd_rgb_properties_detected: Vec<String>,
    pub asusd_brightness_methods_detected: Vec<String>,
    pub asusd_brightness_properties_detected: Vec<String>,
    pub asusd_mode_methods_detected: Vec<String>,
    pub asusd_mode_properties_detected: Vec<String>,
    pub asusd_speed_methods_detected: Vec<String>,
    pub asusd_speed_properties_detected: Vec<String>,
    pub asusd_zone_methods_detected: Vec<String>,
    pub asusd_zone_properties_detected: Vec<String>,
    pub asusd_verified_aura_interface: bool,
    #[serde(default)]
    pub asusd_version: Option<String>,
    #[serde(default)]
    pub asusd_abi: Option<String>,

    #[serde(default)]
    pub native_aura_hid_detected: bool,
    #[serde(default)]
    pub native_aura_hid_supported: bool,
    #[serde(default)]
    pub dmi_board_name: Option<String>,
    #[serde(default)]
    pub native_aura_hid_devices: Vec<LightingHidDeviceDiagnostics>,

    #[serde(default)]
    pub helper_api_version: Option<u32>,
    #[serde(default)]
    pub helper_expected_api_version: Option<u32>,
    #[serde(default)]
    pub helper_compatible: bool,
    #[serde(default)]
    pub helper_lighting_category_available: bool,
    #[serde(default)]
    pub polkit_available: bool,
    #[serde(default)]
    pub aura_alias_present: bool,
    #[serde(default)]
    pub aura_alias_matches_selected_device: bool,
    #[serde(default)]
    pub native_write_readiness: String,
    #[serde(default)]
    pub physical_validation_recorded: bool,

    pub active_backend: String,
    pub fallback_reason: Option<String>,
    pub unavailable_reason: Option<String>,
    pub permission_warning: Option<String>,
    pub last_probe_error: Option<String>,
    pub probe_errors: Vec<String>,
    pub recommended_action: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn native_aura_readiness_reason(
    supported_count: usize,
    asusd_owned: bool,
    helper_compatible: bool,
    lighting_category: bool,
    polkit_available: bool,
    alias_present: bool,
    alias_matches: bool,
) -> &'static str {
    if supported_count == 0 {
        "identity_mismatch"
    } else if supported_count > 1 {
        "ambiguous_candidates"
    } else if asusd_owned {
        "suppressed_by_asusd_owner"
    } else if !helper_compatible {
        "helper_incompatible_or_unreachable"
    } else if !lighting_category {
        "lighting_category_missing"
    } else if !polkit_available {
        "polkit_missing"
    } else if !alias_present {
        "aura_alias_missing"
    } else if !alias_matches {
        "aura_alias_mismatch"
    } else if !NATIVE_AURA_RGB_WRITES_ENABLED {
        NATIVE_AURA_WRITE_UNAVAILABLE_REASON
    } else {
        "ready_for_supervised_write"
    }
}

impl LightingDiagnostics {
    pub fn unknown() -> Self {
        Self {
            selected_backend_kind: LightingBackendKind::None,
            capabilities: LightingCaps::default(),
            supports_argb: false,
            supports_zones: false,
            supports_per_key: false,
            keyboard_backlight_detected: false,
            keyboard_backlight_backend: None,
            keyboard_backlight_device: None,
            keyboard_backlight_path: None,
            keyboard_backlight_brightness_path: None,
            keyboard_backlight_current_brightness: None,
            keyboard_backlight_max_brightness: None,
            keyboard_backlight_readable: false,
            keyboard_backlight_writable: false,
            keyboard_backlight_direct_writable: false,
            keyboard_backlight_privileged_writable: false,
            keyboard_backlight_authorization_required: false,
            keyboard_backlight_authorization: "not_applicable".to_string(),
            supports_brightness: false,
            supports_modes: false,
            supported_modes: Vec::new(),
            active_mode: None,
            supports_speed: false,
            supported_speeds: Vec::new(),
            supported_zones: Vec::new(),
            supports_rgb: false,
            rgb_backend_detected: false,
            rgb_backend_name: None,
            rgb_current_hex: None,
            asusd_service_detected: false,
            asusd_service_name: None,
            asusd_services_checked: Vec::new(),
            asusd_object_paths_checked: Vec::new(),
            asusd_interfaces_detected: Vec::new(),
            asusd_aura_interface_detected: false,
            asusd_keyboard_interface_detected: false,
            asusd_potential_aura_interfaces: Vec::new(),
            asusd_rgb_methods_detected: Vec::new(),
            asusd_rgb_properties_detected: Vec::new(),
            asusd_brightness_methods_detected: Vec::new(),
            asusd_brightness_properties_detected: Vec::new(),
            asusd_mode_methods_detected: Vec::new(),
            asusd_mode_properties_detected: Vec::new(),
            asusd_speed_methods_detected: Vec::new(),
            asusd_speed_properties_detected: Vec::new(),
            asusd_zone_methods_detected: Vec::new(),
            asusd_zone_properties_detected: Vec::new(),
            asusd_verified_aura_interface: false,
            asusd_version: None,
            asusd_abi: None,
            native_aura_hid_detected: false,
            native_aura_hid_supported: false,
            dmi_board_name: None,
            native_aura_hid_devices: Vec::new(),
            helper_api_version: None,
            helper_expected_api_version: None,
            helper_compatible: false,
            helper_lighting_category_available: false,
            polkit_available: false,
            aura_alias_present: false,
            aura_alias_matches_selected_device: false,
            native_write_readiness: "not_evaluated".to_string(),
            physical_validation_recorded: false,
            active_backend: "none".to_string(),
            fallback_reason: None,
            unavailable_reason: None,
            permission_warning: None,
            last_probe_error: None,
            probe_errors: Vec::new(),
            recommended_action: None,
        }
    }

    pub fn summary_line(&self) -> String {
        if self.supports_rgb {
            format!(
                "RGB lighting is available through {}.",
                self.rgb_backend_name
                    .as_deref()
                    .unwrap_or(self.active_backend.as_str())
            )
        } else if self.supports_brightness {
            self.fallback_reason.clone().unwrap_or_else(|| {
                "Keyboard brightness is available, but RGB colour control is not available."
                    .to_string()
            })
        } else {
            self.unavailable_reason
                .clone()
                .unwrap_or_else(|| "No keyboard lighting backend is available.".to_string())
        }
    }

    pub fn to_report_text(&self) -> String {
        let mut lines = Vec::new();
        lines.push("ROG Helper Lighting Diagnostics".to_string());
        lines.push("===============================".to_string());
        lines.push(String::new());
        lines.push("Summary:".to_string());
        lines.push(format!(
            "- Active backend: {}",
            display_backend_name(&self.active_backend)
        ));
        lines.push(format!(
            "- Keyboard backlight detected: {}",
            yes_no(self.keyboard_backlight_detected)
        ));
        lines.push(format!(
            "- Brightness control: {}",
            availability_text(self.supports_brightness, self.keyboard_backlight_writable)
        ));
        lines.push(format!(
            "- RGB control: {}",
            if self.supports_rgb {
                "available"
            } else {
                "not available"
            }
        ));
        lines.push(format!(
            "- ARGB / multi-zone: {}",
            yes_no(self.supports_argb)
        ));
        lines.push(format!("- Per-key RGB: {}", yes_no(self.supports_per_key)));
        lines.push(format!(
            "- Effect speed: {}",
            if self.supports_speed {
                "available"
            } else {
                "not available"
            }
        ));
        lines.push(format!(
            "- Supported speeds: {}",
            list_text(&self.supported_speeds)
        ));
        lines.push(format!("- Zones: {}", list_text(&self.supported_zones)));
        lines.push(format!("- Reason: {}", self.summary_line()));
        lines.push(format!(
            "- Aura support: {}",
            if self.rgb_backend_detected {
                "detected"
            } else if self.asusd_potential_aura_interfaces.is_empty() {
                "not detected through asusd"
            } else {
                "potential interface detected"
            }
        ));
        lines.push(format!(
            "- asusd status: {}",
            if self.asusd_service_detected {
                format!(
                    "service detected ({})",
                    self.asusd_service_name
                        .as_deref()
                        .unwrap_or("name not recorded")
                )
            } else {
                "service not detected".to_string()
            }
        ));
        if let Some(action) = &self.recommended_action {
            lines.push(format!("- Recommended action: {action}"));
        }

        lines.push(String::new());
        lines.push("Backend candidates:".to_string());
        lines.push(format!(
            "- asusd-aura: detected={}, verified={}",
            yes_no(self.asusd_service_detected),
            yes_no(self.asusd_verified_aura_interface)
        ));
        lines.push(format!(
            "- native-aura-hid: detected={}, supported={}",
            yes_no(self.native_aura_hid_detected),
            yes_no(self.native_aura_hid_supported)
        ));
        lines.push(format!(
            "- sysfs-led: detected={}, brightness={}",
            yes_no(self.keyboard_backlight_detected),
            yes_no(self.supports_brightness)
        ));
        lines.push(format!("- Selected: {}", self.active_backend));
        let selection_reason = self
            .fallback_reason
            .clone()
            .unwrap_or_else(|| self.summary_line());
        lines.push(format!("- Reason: {selection_reason}"));

        lines.push(String::new());
        lines.push("Sysfs Keyboard Backlight:".to_string());
        lines.push(format!(
            "- Device: {}",
            opt_text(self.keyboard_backlight_device.as_deref())
        ));
        lines.push(format!(
            "- Backend: {}",
            opt_text(self.keyboard_backlight_backend.as_deref())
        ));
        lines.push(format!(
            "- Path: {}",
            opt_text(self.keyboard_backlight_path.as_deref())
        ));
        lines.push(format!(
            "- Brightness path: {}",
            opt_text(self.keyboard_backlight_brightness_path.as_deref())
        ));
        lines.push(format!(
            "- Brightness: {}",
            opt_u32(self.keyboard_backlight_current_brightness)
        ));
        lines.push(format!(
            "- Max brightness: {}",
            opt_u32(self.keyboard_backlight_max_brightness)
        ));
        lines.push(format!(
            "- Readable: {}",
            yes_no(self.keyboard_backlight_readable)
        ));
        lines.push(format!(
            "- Writable: {}",
            yes_no(self.keyboard_backlight_writable)
        ));
        lines.push(format!(
            "- Direct writable: {}",
            yes_no(self.keyboard_backlight_direct_writable)
        ));
        lines.push(format!(
            "- Privileged writable: {}",
            yes_no(self.keyboard_backlight_privileged_writable)
        ));
        lines.push(format!(
            "- Authorization required: {}",
            yes_no(self.keyboard_backlight_authorization_required)
        ));
        lines.push(format!(
            "- Authorization: {}",
            self.keyboard_backlight_authorization
        ));
        lines.push(format!(
            "- Supported modes: {}",
            if self.keyboard_backlight_detected {
                "Off, Static"
            } else {
                "(none)"
            }
        ));
        lines.push(format!("- Supports RGB: {}", yes_no(false)));

        lines.push(String::new());
        lines.push("ASUS/Aura DBus Probe:".to_string());
        lines.push(format!(
            "- Services checked: {}",
            list_text(&self.asusd_services_checked)
        ));
        lines.push(format!(
            "- Service detected: {}",
            if self.asusd_service_detected {
                opt_text(self.asusd_service_name.as_deref()).to_string()
            } else {
                "no".to_string()
            }
        ));
        lines.push(format!(
            "- Object paths checked: {}",
            list_text(&self.asusd_object_paths_checked)
        ));
        lines.push(format!(
            "- Interfaces detected: {}",
            list_text(&self.asusd_interfaces_detected)
        ));
        lines.push(format!(
            "- Aura-like interface found: {}",
            yes_no(
                self.asusd_aura_interface_detected
                    || !self.asusd_potential_aura_interfaces.is_empty()
            )
        ));
        lines.push(format!(
            "- Keyboard-like interface found: {}",
            yes_no(self.asusd_keyboard_interface_detected)
        ));
        lines.push(format!(
            "- Potential Aura interfaces: {}",
            list_text(&self.asusd_potential_aura_interfaces)
        ));
        lines.push(format!(
            "- RGB methods found: {}",
            list_text(&self.asusd_rgb_methods_detected)
        ));
        lines.push(format!(
            "- RGB properties found: {}",
            list_text(&self.asusd_rgb_properties_detected)
        ));
        lines.push(format!(
            "- Brightness methods found: {}",
            list_text(&self.asusd_brightness_methods_detected)
        ));
        lines.push(format!(
            "- Brightness properties found: {}",
            list_text(&self.asusd_brightness_properties_detected)
        ));
        lines.push(format!(
            "- Mode methods found: {}",
            list_text(&self.asusd_mode_methods_detected)
        ));
        lines.push(format!(
            "- Mode properties found: {}",
            list_text(&self.asusd_mode_properties_detected)
        ));
        lines.push(format!(
            "- Speed methods found: {}",
            list_text(&self.asusd_speed_methods_detected)
        ));
        lines.push(format!(
            "- Speed properties found: {}",
            list_text(&self.asusd_speed_properties_detected)
        ));
        lines.push(format!(
            "- Zone methods found: {}",
            list_text(&self.asusd_zone_methods_detected)
        ));
        lines.push(format!(
            "- Zone properties found: {}",
            list_text(&self.asusd_zone_properties_detected)
        ));
        lines.push(format!(
            "- Verified Aura contract: {}",
            yes_no(self.asusd_verified_aura_interface)
        ));
        lines.push(format!(
            "- asusd version: {}",
            opt_text(self.asusd_version.as_deref())
        ));
        lines.push(format!(
            "- asusd ABI: {}",
            opt_text(self.asusd_abi.as_deref())
        ));
        lines.push(format!("- Probe errors: {}", list_text(&self.probe_errors)));

        lines.push(String::new());
        lines.push("Native ASUS Aura HID Discovery:".to_string());
        lines.push(format!(
            "- DMI board: {}",
            opt_text(self.dmi_board_name.as_deref())
        ));
        lines.push(format!(
            "- ASUS HID detected: {}",
            yes_no(self.native_aura_hid_detected)
        ));
        lines.push(format!(
            "- Verified native protocol: {}",
            yes_no(self.native_aura_hid_supported)
        ));
        lines.push(format!(
            "- ASUS HID candidates: {} (verified: {})",
            self.native_aura_hid_devices.len(),
            self.native_aura_hid_devices
                .iter()
                .filter(|device| device.supported)
                .count()
        ));
        if self.native_aura_hid_devices.is_empty() {
            lines.push("- Devices: none".to_string());
        } else {
            for device in &self.native_aura_hid_devices {
                lines.push(format!("- Device: {}", device.hidraw_name));
                lines.push(format!(
                    "  Canonical identity: {}",
                    opt_text(device.canonical_device_identity.as_deref())
                ));
                lines.push(format!(
                    "  Physical identity SHA-256: {}",
                    opt_text(device.physical_path_sha256.as_deref())
                ));
                lines.push(format!(
                    "  Product: {} / {}",
                    opt_text(device.manufacturer.as_deref()),
                    opt_text(device.product_name.as_deref())
                ));
                lines.push(format!(
                    "  VID:PID/interface: {}:{} / {}",
                    opt_text(device.vendor_id.as_deref()),
                    opt_text(device.product_id.as_deref()),
                    opt_text(device.interface_number.as_deref())
                ));
                lines.push(format!("  Driver: {}", opt_text(device.driver.as_deref())));
                lines.push(format!(
                    "  Device-node mode: {}",
                    device
                        .device_node_mode
                        .map(|mode| format!("{mode:04o}"))
                        .unwrap_or_else(|| "(unknown)".to_string())
                ));
                lines.push(format!(
                    "  Descriptor SHA-256: {}",
                    opt_text(device.report_descriptor_sha256.as_deref())
                ));
                lines.push(format!(
                    "  Descriptor length: {} bytes",
                    opt_u32(device.report_descriptor_bytes)
                ));
                lines.push(format!(
                    "  Output report: payload={} total={}",
                    opt_u32(device.output_report_payload_bytes),
                    opt_u32(device.output_report_total_bytes)
                ));
                lines.push(format!(
                    "  Protocol: {} ({})",
                    opt_text(device.protocol_family.as_deref()),
                    if device.supported {
                        "supported"
                    } else {
                        "diagnostic-only"
                    }
                ));
                if !device.rejection_reasons.is_empty() {
                    lines.push(format!(
                        "  Rejected because: {}",
                        list_text(&device.rejection_reasons)
                    ));
                }
            }
        }

        lines.push(String::new());
        lines.push("Native Aura Write Readiness (read-only checks):".to_string());
        lines.push(format!(
            "- Helper API: detected={}, expected={}",
            opt_u32(self.helper_api_version),
            opt_u32(self.helper_expected_api_version)
        ));
        lines.push(format!(
            "- Helper compatible: {}",
            yes_no(self.helper_compatible)
        ));
        lines.push(format!(
            "- PolicyKit available: {}",
            yes_no(self.polkit_available)
        ));
        lines.push(format!(
            "- Lighting category available: {}",
            yes_no(self.helper_lighting_category_available)
        ));
        lines.push(format!(
            "- /dev/rog-helper-aura present: {}",
            yes_no(self.aura_alias_present)
        ));
        lines.push(format!(
            "- Alias matches verified device: {}",
            yes_no(self.aura_alias_matches_selected_device)
        ));
        lines.push(format!(
            "- Write readiness: {}",
            self.native_write_readiness
        ));
        lines.push(format!(
            "- Physical target validation recorded: {}",
            yes_no(self.physical_validation_recorded)
        ));

        lines.push(String::new());
        lines.push("Decision:".to_string());
        lines.push(format!(
            "- has_kbd_backlight: {}",
            yes_no(self.keyboard_backlight_detected)
        ));
        lines.push(format!("- has_aura: {}", yes_no(self.rgb_backend_detected)));
        lines.push(format!("- supports_rgb: {}", yes_no(self.supports_rgb)));
        lines.push(format!("- supports_speed: {}", yes_no(self.supports_speed)));
        lines.push(format!(
            "- supported_zones: {}",
            list_text(&self.supported_zones)
        ));
        lines.push(format!(
            "- selected backend: {}",
            display_backend_name(&self.active_backend)
        ));
        lines.push(format!(
            "- fallback reason: {}",
            opt_text(self.fallback_reason.as_deref())
        ));
        lines.push(format!(
            "- unavailable reason: {}",
            opt_text(self.unavailable_reason.as_deref())
        ));

        let mut warnings = Vec::new();
        if let Some(warning) = &self.permission_warning {
            warnings.push(warning.clone());
        }
        if !self.supports_rgb && self.supports_brightness {
            warnings.push(
                "Keyboard brightness is available through the sysfs LED backend, but RGB colour control is not available because no Aura/RGB backend was detected."
                    .to_string(),
            );
        }
        if self.asusd_service_detected && !self.rgb_backend_detected {
            warnings.push(
                "asusd is running, but no Aura/RGB keyboard interface was found in the detected DBus interfaces. This laptop or asusd version may not expose RGB control through DBus."
                    .to_string(),
            );
        }
        if !self.asusd_potential_aura_interfaces.is_empty() && !self.rgb_backend_detected {
            warnings.push(
                "Potential Aura/RGB interface detected, but rog-helper does not yet implement this interface. Please include the introspection output in a GitHub issue."
                    .to_string(),
            );
        }
        if let Some(error) = &self.last_probe_error {
            warnings.push(format!("Last probe error: {error}"));
        }
        if !self.probe_errors.is_empty() {
            warnings.extend(
                self.probe_errors
                    .iter()
                    .map(|e| format!("Probe error: {e}")),
            );
        }

        lines.push(String::new());
        lines.push("Warnings:".to_string());
        if warnings.is_empty() {
            lines.push("- none".to_string());
        } else {
            for warning in warnings {
                lines.push(format!("- {warning}"));
            }
        }

        lines.join("\n")
    }
}

fn display_backend_name(value: &str) -> String {
    match normalize_lighting_word(value).as_str() {
        "sysfsled" => "Sysfs LED keyboard backlight".to_string(),
        "asusdaura" => "ASUS Aura DBus".to_string(),
        "none" | "" => "None".to_string(),
        _ => value.to_string(),
    }
}

fn availability_text(supported: bool, writable: bool) -> &'static str {
    match (supported, writable) {
        (true, true) => "available",
        (true, false) => "read-only",
        (false, _) => "not available",
    }
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

fn opt_text(value: Option<&str>) -> &str {
    value.filter(|v| !v.trim().is_empty()).unwrap_or("(none)")
}

fn opt_u32(value: Option<u32>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "(none)".to_string())
}

fn list_text(values: &[String]) -> String {
    if values.is_empty() {
        "(none)".to_string()
    } else {
        values.join(", ")
    }
}

fn normalize_lighting_word(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn parse_hex_byte(value: &str) -> RogResult<u8> {
    u8::from_str_radix(value, 16)
        .map_err(|e| RogError::InvalidInput(format!("invalid RGB hex byte '{value}': {e}")))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCaps {
    pub has_profiles: bool,
    pub has_fan_curves: bool,
    pub has_fan_reading: bool,
    pub has_charge_limit: bool,
    pub has_gpu_modes: bool,
    pub has_aura: bool,
    pub has_kbd_backlight: bool,
    pub has_fan_manual_percent: bool,
    pub has_fan_manual_rpm_target: bool,
    pub has_individual_fan_control: bool,
    pub has_fan_sync_control: bool,
    pub has_fan_boost: bool,
    pub fan_count: u32,
    pub fan_backend: String,
    #[serde(default)]
    pub lighting_backend: String,
    #[serde(default)]
    pub gpu_backend: String,
    #[serde(default)]
    pub battery_limit_backend: String,
    #[serde(default)]
    pub battery_limit_direct_write: bool,
    #[serde(default)]
    pub battery_limit_privileged_write: bool,
    #[serde(default)]
    pub battery_limit_authorization: String,
    #[serde(default)]
    pub gpu_supported_modes: Vec<String>,
    #[serde(default)]
    pub gpu_external_authorization: String,
    #[serde(default)]
    pub gpu_switch_state: GpuSwitchState,
    #[serde(default)]
    pub gpu_switch_hint: String,
    #[serde(default)]
    pub requires_logout_for_gpu_switch: bool,
    pub requires_reboot_for_gpu_switch: bool,
    pub profile_access: FeatureAvailability,
    pub charge_limit_access: FeatureAvailability,
    pub gpu_mode_access: FeatureAvailability,
    pub kbd_backlight_access: FeatureAvailability,

    /// Raw discovery info for diagnostics (bus names, interfaces, sysfs hints, etc.).
    pub endpoints: Vec<String>,
    pub notes: Vec<String>,
}

impl DeviceCaps {
    pub fn unknown() -> Self {
        Self {
            has_profiles: false,
            has_fan_curves: false,
            has_fan_reading: false,
            has_charge_limit: false,
            has_gpu_modes: false,
            has_aura: false,
            has_kbd_backlight: false,
            has_fan_manual_percent: false,
            has_fan_manual_rpm_target: false,
            has_individual_fan_control: false,
            has_fan_sync_control: false,
            has_fan_boost: false,
            fan_count: 0,
            fan_backend: "unknown".to_string(),
            lighting_backend: "none".to_string(),
            gpu_backend: "none".to_string(),
            battery_limit_backend: "none".to_string(),
            battery_limit_direct_write: false,
            battery_limit_privileged_write: false,
            battery_limit_authorization: "not_required".to_string(),
            gpu_supported_modes: Vec::new(),
            gpu_external_authorization: "unavailable".to_string(),
            gpu_switch_state: GpuSwitchState::Unavailable,
            gpu_switch_hint: "supergfxd availability has not been probed yet.".to_string(),
            requires_logout_for_gpu_switch: false,
            requires_reboot_for_gpu_switch: false,
            profile_access: FeatureAvailability::unknown(),
            charge_limit_access: FeatureAvailability::unknown(),
            gpu_mode_access: FeatureAvailability::unknown(),
            kbd_backlight_access: FeatureAvailability::unknown(),
            endpoints: Vec::new(),
            notes: vec!["Capabilities not probed yet.".to_string()],
        }
    }
}

/// Canonical internal availability semantics shared across feature, setup,
/// permission, and CPU-control status models. Existing DBus strings remain
/// unchanged; this type prevents UI pages from interpreting each model
/// differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContractStatus {
    Unknown,
    Available,
    Unsupported,
    ReadOnly,
    MissingDependency,
    PermissionDenied,
    TransientFailure,
    Unavailable,
}

impl ContractStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Checking",
            Self::Available => "Available",
            Self::Unsupported => "Unsupported",
            Self::ReadOnly => "Read-only",
            Self::MissingDependency => "Missing dependency",
            Self::PermissionDenied => "Permission denied",
            Self::TransientFailure => "Temporarily unavailable",
            Self::Unavailable => "Unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FeatureAccessState {
    Unknown,
    Available,
    Unsupported,
    MissingBackend,
    PermissionDenied,
    TemporarilyUnavailable,
}

impl FeatureAccessState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Available => "available",
            Self::Unsupported => "unsupported",
            Self::MissingBackend => "missing_backend",
            Self::PermissionDenied => "permission_denied",
            Self::TemporarilyUnavailable => "temporarily_unavailable",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "available" => Self::Available,
            "unsupported" => Self::Unsupported,
            "missing_backend" => Self::MissingBackend,
            "permission_denied" => Self::PermissionDenied,
            "temporarily_unavailable" => Self::TemporarilyUnavailable,
            _ => Self::Unknown,
        }
    }

    pub fn contract_status(self) -> ContractStatus {
        match self {
            Self::Unknown => ContractStatus::Unknown,
            Self::Available => ContractStatus::Available,
            Self::Unsupported => ContractStatus::Unsupported,
            Self::MissingBackend => ContractStatus::MissingDependency,
            Self::PermissionDenied => ContractStatus::PermissionDenied,
            Self::TemporarilyUnavailable => ContractStatus::TransientFailure,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureAvailability {
    pub status: FeatureAccessState,
    pub reason: String,
}

impl FeatureAvailability {
    pub fn new(status: FeatureAccessState, reason: impl Into<String>) -> Self {
        Self {
            status,
            reason: reason.into(),
        }
    }

    pub fn unknown() -> Self {
        Self::new(
            FeatureAccessState::Unknown,
            "Capability support has not been probed yet.",
        )
    }

    pub fn is_available(&self) -> bool {
        self.status == FeatureAccessState::Available
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DependencyKind {
    RogHelperd,
    Asusd,
    Supergfxd,
    UPower,
    NvidiaSmi,
}

impl DependencyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RogHelperd => "rog_helperd",
            Self::Asusd => "asusd",
            Self::Supergfxd => "supergfxd",
            Self::UPower => "upower",
            Self::NvidiaSmi => "nvidia_smi",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "rog_helperd" | "rog-helperd" => Some(Self::RogHelperd),
            "asusd" => Some(Self::Asusd),
            "supergfxd" => Some(Self::Supergfxd),
            "upower" => Some(Self::UPower),
            "nvidia_smi" | "nvidia-smi" => Some(Self::NvidiaSmi),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RogHelperd => "rog-helperd",
            Self::Asusd => "asusd",
            Self::Supergfxd => "supergfxd",
            Self::UPower => "UPower",
            Self::NvidiaSmi => "nvidia-smi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DependencyState {
    Unknown,
    Connected,
    Ready,
    NotAvailable,
    Inactive,
    Unreachable,
    Incompatible,
    NotRelevant,
}

impl DependencyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Connected => "connected",
            Self::Ready => "ready",
            Self::NotAvailable => "not_available",
            Self::Inactive => "inactive",
            Self::Unreachable => "unreachable",
            Self::Incompatible => "incompatible",
            Self::NotRelevant => "not_relevant",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "connected" => Self::Connected,
            "ready" => Self::Ready,
            "not_available" => Self::NotAvailable,
            "inactive" => Self::Inactive,
            "unreachable" => Self::Unreachable,
            "incompatible" => Self::Incompatible,
            "not_relevant" => Self::NotRelevant,
            _ => Self::Unknown,
        }
    }

    pub fn is_ready(self) -> bool {
        matches!(self, Self::Connected | Self::Ready | Self::NotRelevant)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Checking",
            Self::Connected => "Connected",
            Self::Ready => "Available",
            Self::NotAvailable => "Not available",
            Self::Inactive => "Inactive",
            Self::Unreachable => "Unreachable",
            Self::Incompatible => "Incompatible API",
            Self::NotRelevant => "Not needed",
        }
    }

    pub fn contract_status(self) -> ContractStatus {
        match self {
            Self::Unknown | Self::NotRelevant => ContractStatus::Unknown,
            Self::Connected | Self::Ready => ContractStatus::Available,
            Self::NotAvailable => ContractStatus::MissingDependency,
            Self::Inactive => ContractStatus::Unavailable,
            Self::Unreachable => ContractStatus::TransientFailure,
            Self::Incompatible => ContractStatus::Unsupported,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyStatus {
    pub kind: DependencyKind,
    pub state: DependencyState,
    pub summary: String,
    pub required_for: Vec<String>,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionKind {
    CpuPolicyWrites,
    KeyboardLightingWrites,
    FanControls,
}

impl PermissionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CpuPolicyWrites => "cpu_policy_writes",
            Self::KeyboardLightingWrites => "keyboard_lighting_writes",
            Self::FanControls => "fan_controls",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "cpu_policy_writes" => Some(Self::CpuPolicyWrites),
            "keyboard_lighting_writes" => Some(Self::KeyboardLightingWrites),
            "fan_controls" => Some(Self::FanControls),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CpuPolicyWrites => "CPU policy writes",
            Self::KeyboardLightingWrites => "Keyboard lighting writes",
            Self::FanControls => "Fan controls",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionState {
    Unknown,
    Writable,
    AuthorizationRequired,
    AuthorizationDenied,
    HelperMissing,
    ReadOnly,
    Unsupported,
    Unavailable,
}

impl PermissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Writable => "writable",
            Self::AuthorizationRequired => "authorization_required",
            Self::AuthorizationDenied => "authorization_denied",
            Self::HelperMissing => "helper_missing",
            Self::ReadOnly => "read_only",
            Self::Unsupported => "unsupported",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "writable" => Self::Writable,
            "authorization_required" => Self::AuthorizationRequired,
            "authorization_denied" => Self::AuthorizationDenied,
            "helper_missing" => Self::HelperMissing,
            "read_only" => Self::ReadOnly,
            "unsupported" => Self::Unsupported,
            "unavailable" => Self::Unavailable,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Checking",
            Self::Writable => "Writable",
            Self::AuthorizationRequired => "Administrator authentication required",
            Self::AuthorizationDenied => "Authorization denied",
            Self::HelperMissing => "Privileged helper missing",
            Self::ReadOnly => "Read-only",
            Self::Unsupported => "Unsupported",
            Self::Unavailable => "Unavailable",
        }
    }

    pub fn contract_status(self) -> ContractStatus {
        match self {
            Self::Unknown => ContractStatus::Unknown,
            Self::Writable => ContractStatus::Available,
            Self::AuthorizationRequired => ContractStatus::Available,
            Self::AuthorizationDenied => ContractStatus::PermissionDenied,
            Self::HelperMissing => ContractStatus::MissingDependency,
            Self::ReadOnly => ContractStatus::ReadOnly,
            Self::Unsupported => ContractStatus::Unsupported,
            Self::Unavailable => ContractStatus::Unavailable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionStatus {
    pub kind: PermissionKind,
    pub state: PermissionState,
    pub summary: String,
    /// Technical paths are deliberately kept out of normal UI summaries.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SetupSeverity {
    Info,
    Warning,
    Error,
}

impl SetupSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "warning" => Self::Warning,
            "error" => Self::Error,
            _ => Self::Info,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupIssue {
    pub severity: SetupSeverity,
    pub title: String,
    pub summary: String,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStatus {
    pub checked_at_ms: u64,
    pub dependencies: Vec<DependencyStatus>,
    pub permissions: Vec<PermissionStatus>,
    pub issues: Vec<SetupIssue>,
}

impl SetupStatus {
    pub fn unknown() -> Self {
        Self {
            checked_at_ms: 0,
            dependencies: Vec::new(),
            permissions: Vec::new(),
            issues: Vec::new(),
        }
    }

    pub fn daemon_unavailable(summary: impl Into<String>) -> Self {
        let summary = summary.into();
        Self {
            checked_at_ms: 0,
            dependencies: vec![DependencyStatus {
                kind: DependencyKind::RogHelperd,
                state: DependencyState::NotAvailable,
                summary: summary.clone(),
                required_for: vec!["application communication".to_string()],
                evidence: Vec::new(),
            }],
            permissions: Vec::new(),
            issues: vec![SetupIssue {
                severity: SetupSeverity::Error,
                title: "rog-helperd is unavailable".to_string(),
                summary,
                guidance: "Start the rog-helper user-session daemon, then refresh these checks. See installation documentation if the service is not installed.".to_string(),
            }],
        }
    }

    pub fn issue_count(&self) -> usize {
        self.issues.len()
    }

    pub fn control_issue_count(&self) -> usize {
        let dependency_issues = self
            .dependencies
            .iter()
            .filter(|entry| {
                matches!(
                    entry.kind,
                    DependencyKind::RogHelperd | DependencyKind::Asusd | DependencyKind::Supergfxd
                )
            })
            .filter(|entry| !entry.state.is_ready() && entry.state != DependencyState::Unknown)
            .count();
        let permission_issues = self
            .permissions
            .iter()
            .filter(|entry| {
                matches!(
                    entry.state,
                    PermissionState::AuthorizationDenied
                        | PermissionState::HelperMissing
                        | PermissionState::Unavailable
                ) || (entry.kind != PermissionKind::FanControls
                    && entry.state == PermissionState::ReadOnly)
            })
            .count();
        dependency_issues + permission_issues
    }

    pub fn dependency(&self, kind: DependencyKind) -> Option<&DependencyStatus> {
        self.dependencies.iter().find(|entry| entry.kind == kind)
    }

    pub fn permission(&self, kind: PermissionKind) -> Option<&PermissionStatus> {
        self.permissions.iter().find(|entry| entry.kind == kind)
    }

    pub fn to_report_text(&self, include_advanced: bool) -> String {
        let mut lines = vec![
            "rog-helper Setup & Access Diagnostics".to_string(),
            "=====================================".to_string(),
            format!("checked_at_ms: {}", self.checked_at_ms),
            format!("setup_issues: {}", self.issue_count()),
            String::new(),
            "Control services".to_string(),
            "----------------".to_string(),
        ];

        for dependency in &self.dependencies {
            lines.push(format!(
                "{}: {} — {}",
                dependency.kind.label(),
                dependency.state.label(),
                dependency.summary
            ));
            if !dependency.required_for.is_empty() {
                lines.push(format!(
                    "  required for: {}",
                    dependency.required_for.join(", ")
                ));
            }
            if include_advanced {
                for evidence in &dependency.evidence {
                    lines.push(format!("  evidence: {evidence}"));
                }
            }
        }

        lines.push(String::new());
        lines.push("Permissions".to_string());
        lines.push("-----------".to_string());
        for permission in &self.permissions {
            lines.push(format!(
                "{}: {} — {}",
                permission.kind.label(),
                permission.state.label(),
                permission.summary
            ));
            if include_advanced {
                for path in &permission.paths {
                    lines.push(format!("  path: {path}"));
                }
            }
        }

        lines.push(String::new());
        lines.push("Setup issues".to_string());
        lines.push("------------".to_string());
        if self.issues.is_empty() {
            lines.push("None".to_string());
        } else {
            for issue in &self.issues {
                lines.push(format!(
                    "[{}] {}: {}",
                    issue.severity.as_str(),
                    issue.title,
                    issue.summary
                ));
                lines.push(format!("  guidance: {}", issue.guidance));
            }
        }

        lines.join("\n")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub timestamp_ms: u64,

    /// Read-only temperature inventory from generic kernel sensor interfaces.
    #[serde(default)]
    pub thermal_sensors: Vec<ThermalSensor>,

    /// Bounded daemon-owned rolling history; absent in older clients/snapshots.
    #[serde(default)]
    pub thermal_history: Vec<ThermalHistorySnapshot>,

    /// Advisory events derived from already collected read-only telemetry.
    #[serde(default)]
    pub thermal_diagnostics: Vec<ThermalDiagnosticEvent>,

    pub cpu_temp_c: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    /// Collection time of the current GPU temperature value, if its source is known.
    #[serde(default)]
    pub gpu_temp_collected_at_ms: Option<u64>,
    pub gpu_usage_percent: Option<f32>,
    pub gpu_vram_used_bytes: Option<u64>,
    pub gpu_vram_total_bytes: Option<u64>,
    pub gpu_core_clock_mhz: Option<u32>,
    pub gpu_memory_clock_mhz: Option<u32>,
    pub gpu_power_w: Option<f32>,
    pub gpu_name: Option<String>,
    pub gpu_uuid: Option<String>,
    pub gpu_pci_bus_id: Option<String>,
    pub gpu_index: Option<u32>,
    pub gpu_telemetry_provider: Option<String>,
    pub gpu_telemetry_status: Option<String>,
    pub temps_c: BTreeMap<String, f32>,

    pub fans_rpm: BTreeMap<String, u32>,
    pub fan_rows: Vec<FanTelemetry>,

    pub power_source: Option<PowerSource>,
    pub battery_percent: Option<f32>,
    pub ac_online: Option<bool>,

    pub battery_state: Option<BatteryState>,
    pub battery_health_percent: Option<f32>,
    pub battery_capacity: Option<BatteryCapacity>,
    pub battery_cycle_count: Option<u32>,
    pub battery_charge_power_w: Option<f32>,
    pub battery_discharge_power_w: Option<f32>,
    pub battery_time_to_empty_s: Option<u64>,
    pub battery_time_to_full_s: Option<u64>,

    // Memory (RAM + swap) telemetry. Values are best-effort and may be unavailable depending on
    // kernel/features/permissions.
    pub mem_total_bytes: Option<u64>,
    pub mem_used_bytes: Option<u64>,
    pub mem_used_percent: Option<f32>,
    pub mem_available_bytes: Option<u64>,
    pub mem_free_bytes: Option<u64>,
    pub mem_cached_bytes: Option<u64>,
    pub mem_buffers_bytes: Option<u64>,
    pub mem_shared_bytes: Option<u64>,
    pub mem_anon_bytes: Option<u64>,

    pub swap_total_bytes: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    pub swap_free_bytes: Option<u64>,
    pub swap_in_pages_per_s: Option<f32>,
    pub swap_out_pages_per_s: Option<f32>,
    pub zram_total_bytes: Option<u64>,
    pub zram_used_bytes: Option<u64>,
    pub zswap_enabled: Option<bool>,

    pub psi_mem_some_avg10: Option<f32>,
    pub psi_mem_some_avg60: Option<f32>,
    pub psi_mem_some_avg300: Option<f32>,
    pub psi_mem_full_avg10: Option<f32>,
    pub psi_mem_full_avg60: Option<f32>,
    pub psi_mem_full_avg300: Option<f32>,

    pub mem_active_bytes: Option<u64>,
    pub mem_inactive_bytes: Option<u64>,
    pub mem_dirty_bytes: Option<u64>,
    pub mem_writeback_bytes: Option<u64>,
    pub mem_slab_bytes: Option<u64>,
    pub mem_sreclaimable_bytes: Option<u64>,
    pub mem_sunreclaim_bytes: Option<u64>,
    pub mem_pagetables_bytes: Option<u64>,
    pub mem_kernelstack_bytes: Option<u64>,
    pub mem_mapped_bytes: Option<u64>,

    pub mem_top_processes: Option<String>,
    pub mem_top_processes_rows: Option<Vec<TopProcessMem>>,
}

impl TelemetrySnapshot {
    pub fn empty_now(timestamp_ms: u64) -> Self {
        Self {
            timestamp_ms,
            thermal_sensors: Vec::new(),
            thermal_history: Vec::new(),
            thermal_diagnostics: Vec::new(),
            cpu_temp_c: None,
            gpu_temp_c: None,
            gpu_temp_collected_at_ms: None,
            gpu_usage_percent: None,
            gpu_vram_used_bytes: None,
            gpu_vram_total_bytes: None,
            gpu_core_clock_mhz: None,
            gpu_memory_clock_mhz: None,
            gpu_power_w: None,
            gpu_name: None,
            gpu_uuid: None,
            gpu_pci_bus_id: None,
            gpu_index: None,
            gpu_telemetry_provider: None,
            gpu_telemetry_status: None,
            temps_c: BTreeMap::new(),
            fans_rpm: BTreeMap::new(),
            fan_rows: Vec::new(),
            power_source: None,
            battery_percent: None,
            ac_online: None,
            battery_state: None,
            battery_health_percent: None,
            battery_capacity: None,
            battery_cycle_count: None,
            battery_charge_power_w: None,
            battery_discharge_power_w: None,
            battery_time_to_empty_s: None,
            battery_time_to_full_s: None,

            mem_total_bytes: None,
            mem_used_bytes: None,
            mem_used_percent: None,
            mem_available_bytes: None,
            mem_free_bytes: None,
            mem_cached_bytes: None,
            mem_buffers_bytes: None,
            mem_shared_bytes: None,
            mem_anon_bytes: None,

            swap_total_bytes: None,
            swap_used_bytes: None,
            swap_free_bytes: None,
            swap_in_pages_per_s: None,
            swap_out_pages_per_s: None,
            zram_total_bytes: None,
            zram_used_bytes: None,
            zswap_enabled: None,

            psi_mem_some_avg10: None,
            psi_mem_some_avg60: None,
            psi_mem_some_avg300: None,
            psi_mem_full_avg10: None,
            psi_mem_full_avg60: None,
            psi_mem_full_avg300: None,

            mem_active_bytes: None,
            mem_inactive_bytes: None,
            mem_dirty_bytes: None,
            mem_writeback_bytes: None,
            mem_slab_bytes: None,
            mem_sreclaimable_bytes: None,
            mem_sunreclaim_bytes: None,
            mem_pagetables_bytes: None,
            mem_kernelstack_bytes: None,
            mem_mapped_bytes: None,

            mem_top_processes: None,
            mem_top_processes_rows: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalSensor {
    pub id: String,
    pub original_label: String,
    pub name: String,
    pub component: String,
    pub value: Option<f32>,
    pub unit: String,
    pub provider: String,
    pub collected_at_ms: u64,
    pub last_successful_at_ms: Option<u64>,
    pub hardware_sample_age_ms: Option<u64>,
    pub availability: String,
    pub identity_confidence: String,
    pub diagnostic_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuCoreTelemetry {
    pub logical_cpu_id: u32,
    pub physical_core_index: Option<u32>,
    pub policy_id: Option<u32>,
    pub thread_index: Option<u32>,
    pub thread_count: Option<u32>,
    pub usage_percent: Option<f32>,
    pub current_freq_mhz: Option<u32>,
    pub min_freq_mhz: Option<u32>,
    pub max_freq_mhz: Option<u32>,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuTelemetry {
    pub timestamp_ms: u64,
    pub temp_c: Option<f32>,
    pub usage_percent: Option<f32>,
    pub avg_freq_mhz: Option<f32>,
    pub package_power_w: Option<f32>,
    pub status: Option<String>,
    pub turbo_boost_enabled: Option<bool>,
    pub governor: Option<String>,
    pub epp: Option<String>,
    pub min_freq_mhz: Option<u32>,
    pub max_freq_mhz: Option<u32>,
    pub per_core: Vec<CpuCoreTelemetry>,
}

impl CpuTelemetry {
    pub fn empty_now(timestamp_ms: u64) -> Self {
        Self {
            timestamp_ms,
            temp_c: None,
            usage_percent: None,
            avg_freq_mhz: None,
            package_power_w: None,
            status: None,
            turbo_boost_enabled: None,
            governor: None,
            epp: None,
            min_freq_mhz: None,
            max_freq_mhz: None,
            per_core: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CpuAccessState {
    Unknown,
    Available,
    AuthorizationRequired,
    AuthorizationDenied,
    HelperMissing,
    ReadOnly,
    Unsupported,
    MissingBackend,
    PermissionDenied,
    TemporarilyUnavailable,
}

impl CpuAccessState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Available => "available",
            Self::AuthorizationRequired => "authorization_required",
            Self::AuthorizationDenied => "authorization_denied",
            Self::HelperMissing => "helper_missing",
            Self::ReadOnly => "read_only",
            Self::Unsupported => "unsupported",
            Self::MissingBackend => "missing_backend",
            Self::PermissionDenied => "permission_denied",
            Self::TemporarilyUnavailable => "temporarily_unavailable",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "available" => Self::Available,
            "authorization_required" => Self::AuthorizationRequired,
            "authorization_denied" => Self::AuthorizationDenied,
            "helper_missing" => Self::HelperMissing,
            "read_only" => Self::ReadOnly,
            "unsupported" => Self::Unsupported,
            "missing_backend" => Self::MissingBackend,
            "permission_denied" => Self::PermissionDenied,
            "temporarily_unavailable" => Self::TemporarilyUnavailable,
            _ => Self::Unknown,
        }
    }

    pub fn is_writable(self) -> bool {
        matches!(self, Self::Available)
    }

    pub fn is_actionable(self) -> bool {
        matches!(
            self,
            Self::Available | Self::AuthorizationRequired | Self::AuthorizationDenied
        )
    }

    pub fn contract_status(self) -> ContractStatus {
        match self {
            Self::Unknown => ContractStatus::Unknown,
            Self::Available => ContractStatus::Available,
            Self::AuthorizationRequired | Self::AuthorizationDenied => {
                ContractStatus::PermissionDenied
            }
            Self::HelperMissing => ContractStatus::MissingDependency,
            Self::ReadOnly => ContractStatus::PermissionDenied,
            Self::Unsupported => ContractStatus::Unsupported,
            Self::MissingBackend => ContractStatus::MissingDependency,
            Self::PermissionDenied => ContractStatus::PermissionDenied,
            Self::TemporarilyUnavailable => ContractStatus::TransientFailure,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CpuAuthorization {
    #[default]
    NotApplicable,
    NotRequired,
    Required,
    Authorized,
    Denied,
    Unavailable,
}

impl CpuAuthorization {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotApplicable => "not_applicable",
            Self::NotRequired => "not_required",
            Self::Required => "required",
            Self::Authorized => "authorized",
            Self::Denied => "denied",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "not_required" => Self::NotRequired,
            "required" => Self::Required,
            "authorized" => Self::Authorized,
            "denied" => Self::Denied,
            "unavailable" => Self::Unavailable,
            _ => Self::NotApplicable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CpuControlKind {
    Boost,
    PowerMode,
    Governor,
    Epp,
    FreqLimits,
    CoreOnline,
}

impl CpuControlKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Boost => "boost",
            Self::PowerMode => "power_mode",
            Self::Governor => "governor",
            Self::Epp => "epp",
            Self::FreqLimits => "freq_limits",
            Self::CoreOnline => "core_online",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "boost" => Some(Self::Boost),
            "power_mode" => Some(Self::PowerMode),
            "governor" => Some(Self::Governor),
            "epp" => Some(Self::Epp),
            "freq_limits" => Some(Self::FreqLimits),
            "core_online" => Some(Self::CoreOnline),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Boost => "Turbo Boost",
            Self::PowerMode => "Power Mode",
            Self::Governor => "Governor",
            Self::Epp => "Energy Performance Preference",
            Self::FreqLimits => "Frequency Limits",
            Self::CoreOnline => "Core Online/Offline",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuPathAccess {
    pub path: String,
    pub readable: bool,
    pub writable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuControlAccess {
    pub kind: CpuControlKind,
    pub status: CpuAccessState,
    pub reason: String,
    #[serde(default)]
    pub direct_write: bool,
    #[serde(default)]
    pub privileged_write: bool,
    #[serde(default)]
    pub authorization: CpuAuthorization,
    pub paths: Vec<CpuPathAccess>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuCaps {
    pub has_cpufreq: bool,
    pub has_epp: bool,
    pub has_boost_toggle: bool,
    pub has_package_power: bool,
    pub policy_writable: bool,
    pub has_min_freq_limit: bool,
    pub has_max_freq_limit: bool,
    pub has_governor: bool,
    pub has_core_online: bool,
    pub scaling_driver: Option<String>,
    pub cpu_count: u32,
    pub thread_count: u32,
    pub governor_choices: Vec<String>,
    pub epp_choices: Vec<String>,
    pub sysfs_paths: Vec<String>,
    pub control_access: Vec<CpuControlAccess>,
}

impl CpuCaps {
    pub fn unknown() -> Self {
        Self {
            has_cpufreq: false,
            has_epp: false,
            has_boost_toggle: false,
            has_package_power: false,
            policy_writable: false,
            has_min_freq_limit: false,
            has_max_freq_limit: false,
            has_governor: false,
            has_core_online: false,
            scaling_driver: None,
            cpu_count: 0,
            thread_count: 0,
            governor_choices: Vec::new(),
            epp_choices: Vec::new(),
            sysfs_paths: Vec::new(),
            control_access: Vec::new(),
        }
    }

    pub fn control_access(&self, kind: CpuControlKind) -> Option<&CpuControlAccess> {
        self.control_access.iter().find(|entry| entry.kind == kind)
    }

    pub fn control_state(&self, kind: CpuControlKind) -> CpuAccessState {
        self.control_access(kind)
            .map(|entry| entry.status)
            .unwrap_or(CpuAccessState::Unknown)
    }

    pub fn control_writable(&self, kind: CpuControlKind) -> bool {
        self.control_state(kind).is_writable()
    }

    pub fn control_actionable(&self, kind: CpuControlKind) -> bool {
        self.control_state(kind).is_actionable()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub caps: DeviceCaps,
    pub telemetry: TelemetrySnapshot,
    pub fan_state: FanState,
    pub cpu_caps: CpuCaps,
    pub cpu: CpuTelemetry,
    pub warnings: Vec<String>,
}

impl AppState {
    pub fn new(caps: DeviceCaps, telemetry: TelemetrySnapshot) -> Self {
        let fans = telemetry
            .fan_rows
            .iter()
            .enumerate()
            .map(|(idx, fan)| FanInfo::read_only_from_telemetry((idx + 1) as u32, fan))
            .collect::<Vec<_>>();
        Self {
            caps,
            fan_state: FanState::from_fans(fans),
            cpu_caps: CpuCaps::unknown(),
            cpu: CpuTelemetry::empty_now(telemetry.timestamp_ms),
            telemetry,
            warnings: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_curve_sanitize_sorts_and_enforces_monotonic() {
        let mut curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 80,
                    duty_percent: 10,
                },
                FanPoint {
                    temp_c: 60,
                    duty_percent: 30,
                },
                FanPoint {
                    temp_c: 90,
                    duty_percent: 20,
                },
            ],
        };

        let warnings = curve.sanitize(FanCurvePolicy::default()).unwrap();
        assert!(!warnings.is_empty());

        assert_eq!(curve.points[0].temp_c, 60);
        assert_eq!(curve.points[1].temp_c, 80);
        assert_eq!(curve.points[2].temp_c, 90);

        // Safe floor should raise 80C/90C to >=20%.
        assert!(curve.points[1].duty_percent >= 20);
        assert!(curve.points[2].duty_percent >= curve.points[1].duty_percent);
    }

    #[test]
    fn fan_curve_sanitize_clamps() {
        let mut curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![FanPoint {
                temp_c: 5,
                duty_percent: 250,
            }],
        };
        let _warnings = curve.sanitize(FanCurvePolicy::default()).unwrap();
        assert_eq!(curve.points[0].temp_c, 30);
        assert_eq!(curve.points[0].duty_percent, 100);
    }

    #[test]
    fn valid_safe_fan_curve_is_accepted() {
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 35,
                    duty_percent: 15,
                },
                FanPoint {
                    temp_c: 75,
                    duty_percent: 70,
                },
                FanPoint {
                    temp_c: 85,
                    duty_percent: 90,
                },
                FanPoint {
                    temp_c: 90,
                    duty_percent: 100,
                },
                FanPoint {
                    temp_c: 95,
                    duty_percent: 100,
                },
            ],
        };

        assert!(curve.validate_safe(FanCurvePolicy::default()).is_ok());
    }

    #[test]
    fn empty_fan_curve_is_rejected() {
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: Vec::new(),
        };

        assert!(curve.validate_safe(FanCurvePolicy::default()).is_err());
    }

    #[test]
    fn unordered_fan_curve_temperature_is_rejected() {
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 60,
                    duty_percent: 40,
                },
                FanPoint {
                    temp_c: 50,
                    duty_percent: 50,
                },
            ],
        };

        assert!(curve.validate_safe(FanCurvePolicy::default()).is_err());
    }

    #[test]
    fn recorded_high_temperature_low_speed_curve_is_rejected() {
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 35,
                    duty_percent: 20,
                },
                FanPoint {
                    temp_c: 90,
                    duty_percent: 20,
                },
            ],
        };

        let policy = FanCurvePolicy {
            safe_floor: Some(SafeFloor {
                temp_c: 85,
                min_duty_percent: 70,
            }),
            ..FanCurvePolicy::default()
        };
        assert!(curve.validate_safe(policy).is_err());
    }

    #[test]
    fn fan_curve_rejects_decreasing_duty_and_equal_temperature() {
        let decreasing = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 40,
                    duty_percent: 50,
                },
                FanPoint {
                    temp_c: 50,
                    duty_percent: 40,
                },
            ],
        };
        let equal_temp = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 50,
                    duty_percent: 40,
                },
                FanPoint {
                    temp_c: 50,
                    duty_percent: 50,
                },
            ],
        };
        assert!(decreasing.validate_safe(FanCurvePolicy::default()).is_err());
        assert!(equal_temp.validate_safe(FanCurvePolicy::default()).is_err());
    }

    #[test]
    fn asus_curve_policy_requires_exactly_eight_points() {
        let policy = FanCurvePolicy {
            exact_point_count: Some(8),
            ..Default::default()
        };
        for count in [7, 9] {
            let curve = FanCurve {
                domain: FanDomain::Cpu,
                points: (0..count)
                    .map(|index| FanPoint {
                        temp_c: 35 + index as u8 * 5,
                        duty_percent: 20 + index as u8 * 5,
                    })
                    .collect(),
            };
            assert!(curve.validate_safe(policy).is_err());
        }
    }

    #[test]
    fn high_temperature_floors_must_be_explicit_for_the_hardware() {
        for temp_c in [85, 90, 95] {
            let curve = FanCurve {
                domain: FanDomain::Cpu,
                points: vec![FanPoint {
                    temp_c,
                    duty_percent: 0,
                }],
            };
            assert!(curve.validate_safe(FanCurvePolicy::default()).is_ok());
        }

        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![FanPoint {
                temp_c: 85,
                duty_percent: 69,
            }],
        };
        let policy = FanCurvePolicy {
            safe_floor: Some(SafeFloor {
                temp_c: 85,
                min_duty_percent: 70,
            }),
            ..FanCurvePolicy::default()
        };
        assert!(curve.validate_safe(policy).is_err());
    }

    #[test]
    fn hardware_write_policy_rejects_curve_without_terminal_coverage() {
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: (0..8)
                .map(|index| FanPoint {
                    temp_c: 30 + index * 5,
                    duty_percent: 10,
                })
                .collect(),
        };
        let error = curve
            .validate_safe(FanCurvePolicy::verified_asus_write())
            .unwrap_err();
        assert!(error.to_string().contains("terminal point"));
    }

    #[test]
    fn verified_write_enforces_only_its_recorded_high_temperature_floors() {
        let decision = FanWritePolicyDecision {
            state: FanWriteSupportState::VerifiedWrite,
            physical_validation_recorded: true,
            minimum_duty_percent: Some(20),
            minimum_temperature_c: Some(30),
            maximum_temperature_c: Some(100),
            high_temperature_c: Some(85),
            high_temperature_minimum_duty_percent: Some(70),
            terminal_temperature_c: Some(95),
            terminal_duty_percent: Some(100),
            ..FanWritePolicyDecision::default()
        };
        let policy = FanCurvePolicy::verified_asus_write_for(&decision).unwrap();
        let curve = |floor_duty, terminal_duty| FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                FanPoint {
                    temp_c: 30,
                    duty_percent: 20,
                },
                FanPoint {
                    temp_c: 40,
                    duty_percent: 25,
                },
                FanPoint {
                    temp_c: 50,
                    duty_percent: 30,
                },
                FanPoint {
                    temp_c: 60,
                    duty_percent: 40,
                },
                FanPoint {
                    temp_c: 70,
                    duty_percent: 50,
                },
                FanPoint {
                    temp_c: 85,
                    duty_percent: floor_duty,
                },
                FanPoint {
                    temp_c: 90,
                    duty_percent: 90,
                },
                FanPoint {
                    temp_c: 95,
                    duty_percent: terminal_duty,
                },
            ],
        };
        assert!(curve(70, 100).validate_safe(policy).is_ok());
        assert!(curve(69, 100).validate_safe(policy).is_err());
        assert!(curve(70, 99).validate_safe(policy).is_err());
        let malformed = FanWritePolicyDecision {
            terminal_temperature_c: Some(80),
            ..decision.clone()
        };
        assert!(FanCurvePolicy::verified_asus_write_for(&malformed).is_err());
        assert!(
            FanCurvePolicy::verified_asus_write_for(&FanWritePolicyDecision::default()).is_err()
        );
    }

    #[test]
    fn read_only_policy_accepts_firmware_curve_ending_below_write_gate() {
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: (0..8)
                .map(|index| FanPoint {
                    temp_c: 40 + index * 5,
                    duty_percent: 20 + index * 5,
                })
                .collect(),
        };
        assert!(curve.validate_safe(FanCurvePolicy::default()).is_ok());
    }

    #[test]
    fn conservative_presets_are_eight_point_safe_drafts() {
        let policy = FanCurvePolicy {
            exact_point_count: Some(8),
            ..Default::default()
        };
        for preset in [
            FanCurvePreset::Quiet,
            FanCurvePreset::Balanced,
            FanCurvePreset::Performance,
        ] {
            let curve = FanCurve {
                domain: FanDomain::Cpu,
                points: preset.points(),
            };
            assert_eq!(curve.points.len(), 8);
            assert!(curve.validate_safe(policy).is_ok(), "{}", preset.label());
        }
    }

    #[test]
    fn multiple_curve_only_fans_do_not_advertise_sync_or_boost() {
        let mut cpu = test_controllable_fan();
        cpu.id = "asus-wmi:cpu".to_string();
        cpu.supports_manual_percent = false;
        cpu.supports_curve = true;
        cpu.fan_write_policy.abi_detected = true;
        cpu.fan_write_policy.curve_readable = true;
        let mut gpu = cpu.clone();
        gpu.id = "asus-wmi:gpu".to_string();
        let caps = FanCaps::from_fans(&[cpu, gpu]);
        assert!(caps.has_fan_curves);
        assert!(caps.fan_curve_readable);
        assert!(!caps.fan_curve_writable);
        assert!(!caps.has_fan_sync_control);
        assert!(!caps.has_fan_boost);
    }

    #[test]
    fn routine_asus_auto_is_noop_only_for_complete_verified_mode_two_readback() {
        let make = |id: &str, mode: u8| {
            let mut fan = test_controllable_fan();
            fan.id = id.to_string();
            fan.label = id.to_string();
            fan.backend = "asus-wmi-curve".to_string();
            fan.mapping_confidence = FanMappingConfidence::HardwareLabel;
            fan.supports_auto = true;
            fan.curve_readback = Some(FanCurveReadback {
                curve: FanCurve {
                    domain: FanDomain::Cpu,
                    points: Vec::new(),
                },
                raw_pwm: Vec::new(),
                enable_mode: mode,
            });
            fan
        };
        let fans = vec![
            make("asus-wmi:cpu", 2),
            make("asus-wmi:gpu", 2),
            make("asus-wmi:mid", 2),
        ];
        assert!(asus_auto_request_is_reported_noop(
            &fans,
            Some("asus-wmi:cpu")
        ));
        assert!(asus_auto_request_is_reported_noop(&fans, None));

        let mut custom_reported = fans.clone();
        custom_reported[1]
            .curve_readback
            .as_mut()
            .unwrap()
            .enable_mode = 1;
        assert!(!asus_auto_request_is_reported_noop(
            &custom_reported,
            Some("asus-wmi:cpu")
        ));
        assert!(!asus_auto_request_is_reported_noop(&fans[..2], None));
        assert!(!asus_auto_request_is_reported_noop(
            &fans,
            Some("PNP0C0B:00:fan1")
        ));
    }

    #[test]
    fn out_of_range_percent_request_is_rejected() {
        let fan = test_controllable_fan();
        let request = FanControlRequest {
            fan_id: "fan1".to_string(),
            mode: FanControlMode::ManualPercent,
            speed_percent: Some(101),
            rpm_target: None,
            curve: None,
            duration_seconds: None,
        };

        assert!(validate_fan_request(&request, &[fan]).is_err());
    }

    #[test]
    fn rpm_target_rejected_when_unsupported() {
        let fan = test_controllable_fan();
        let request = FanControlRequest {
            fan_id: "fan1".to_string(),
            mode: FanControlMode::ManualRpmTarget,
            speed_percent: None,
            rpm_target: Some(3000),
            curve: None,
            duration_seconds: None,
        };

        assert!(validate_fan_request(&request, &[fan]).is_err());
    }

    #[test]
    fn unknown_fan_id_rejected() {
        let request = FanControlRequest {
            fan_id: "missing".to_string(),
            mode: FanControlMode::Auto,
            speed_percent: None,
            rpm_target: None,
            curve: None,
            duration_seconds: None,
        };

        assert!(validate_fan_request(&request, &[]).is_err());
    }

    fn test_controllable_fan() -> FanInfo {
        FanInfo {
            id: "fan1".to_string(),
            index: 1,
            label: "Fan 1".to_string(),
            mapping_confidence: FanMappingConfidence::Unknown,
            current_rpm: Some(1000),
            telemetry_source: "fixture".to_string(),
            sampled_at_ms: 1,
            freshness: "fresh".to_string(),
            telemetry_reason: "fresh_numeric".to_string(),
            min_rpm: None,
            max_rpm: None,
            current_percent: None,
            rpm_readable: true,
            pwm_endpoint_verified: true,
            direct_write: true,
            privileged_write: false,
            authorization: "not_required".to_string(),
            access_state: "direct".to_string(),
            controllable: true,
            supports_manual_percent: true,
            supports_manual_rpm_target: false,
            supports_curve: false,
            supports_auto: true,
            fan_write_policy: FanWritePolicyDecision::default(),
            curve_readback: None,
            rollback_available: true,
            backend: "test".to_string(),
            endpoints: Vec::new(),
            notes: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[test]
    fn battery_limit_clamps_default() {
        assert_eq!(BatteryLimitPercent::clamp_default(10).0, 40);
        assert_eq!(BatteryLimitPercent::clamp_default(80).0, 80);
        assert_eq!(BatteryLimitPercent::clamp_default(150).0, 100);
    }

    #[test]
    fn battery_control_range_rejects_values_outside_shared_contract() {
        assert!(BatteryLimitPercent(20).validate_control().is_ok());
        assert!(BatteryLimitPercent(100).validate_control().is_ok());
        assert!(matches!(
            BatteryLimitPercent(19).validate_control(),
            Err(RogError::InvalidInput(_))
        ));
        assert!(matches!(
            BatteryLimitPercent(101).validate_control(),
            Err(RogError::InvalidInput(_))
        ));
    }

    #[test]
    fn rgb_hex_parser_accepts_hash_and_plain_rrggbb() {
        assert_eq!(
            RgbColor::parse_hex("#1A2b3C").unwrap(),
            RgbColor::new(26, 43, 60)
        );
        assert_eq!(
            RgbColor::parse_hex("00ff7F").unwrap(),
            RgbColor::new(0, 255, 127)
        );
        assert_eq!(RgbColor::new(10, 11, 12).to_hex(), "#0A0B0C");
    }

    #[test]
    fn rgb_hex_parser_rejects_invalid_values() {
        for value in ["", "#123", "12345G", "#00112233", "red"] {
            assert!(
                RgbColor::parse_hex(value).is_err(),
                "{value} should be invalid"
            );
        }
    }

    #[test]
    fn lighting_mode_parser_normalizes_user_facing_aliases() {
        assert_eq!(LightingMode::parse_label("Off"), Some(LightingMode::Off));
        assert_eq!(
            LightingMode::parse_label("Breathing"),
            Some(LightingMode::Breathe)
        );
        assert_eq!(
            LightingMode::parse_label("colour wave"),
            Some(LightingMode::Wave)
        );
        assert_eq!(
            LightingMode::parse_label("flashing"),
            Some(LightingMode::Strobe)
        );
        assert_eq!(LightingMode::parse_label("not-a-mode"), None);
    }

    fn test_lighting_caps() -> LightingCaps {
        LightingCaps {
            backend: LightingBackendKind::NativeAuraHid,
            supports_rgb: true,
            supported_modes: vec![
                LightingMode::Static,
                LightingMode::Breathe,
                LightingMode::RainbowWave,
            ],
            supported_speeds: vec![
                LightingSpeed::Slow,
                LightingSpeed::Medium,
                LightingSpeed::Fast,
            ],
            supported_directions: vec![LightingDirection::Right, LightingDirection::Left],
            modes_requiring_primary_rgb: vec![LightingMode::Static, LightingMode::Breathe],
            modes_supporting_secondary_rgb: vec![LightingMode::Breathe],
            modes_supporting_speed: vec![LightingMode::Breathe, LightingMode::RainbowWave],
            modes_supporting_direction: vec![LightingMode::RainbowWave],
            writable: true,
            ..LightingCaps::default()
        }
    }

    fn static_request() -> LightingApplyRequest {
        LightingApplyRequest {
            mode: LightingMode::Static,
            primary_rgb: Some(RgbColor::new(255, 0, 0)),
            secondary_rgb: None,
            brightness: None,
            speed: None,
            direction: None,
            zone: None,
            apply_to_all: false,
        }
    }

    #[test]
    fn lighting_request_validation_accepts_capability_gated_request() {
        assert!(static_request()
            .validate_against(&test_lighting_caps())
            .is_ok());

        let breathe = LightingApplyRequest {
            mode: LightingMode::Breathe,
            primary_rgb: Some(RgbColor::new(1, 2, 3)),
            secondary_rgb: Some(RgbColor::new(4, 5, 6)),
            speed: Some(LightingSpeed::Fast),
            ..static_request()
        };
        assert!(breathe.validate_against(&test_lighting_caps()).is_ok());
    }

    #[test]
    fn lighting_request_validation_rejects_invalid_mode_and_missing_colour() {
        let mut request = static_request();
        request.mode = LightingMode::Pulse;
        assert!(request.validate_against(&test_lighting_caps()).is_err());

        request.mode = LightingMode::Static;
        request.primary_rgb = None;
        assert!(request.validate_against(&test_lighting_caps()).is_err());
    }

    #[test]
    fn lighting_request_validation_rejects_irrelevant_controls() {
        let caps = test_lighting_caps();

        let mut request = static_request();
        request.speed = Some(LightingSpeed::Medium);
        assert!(request.validate_against(&caps).is_err());

        let mut request = static_request();
        request.direction = Some(LightingDirection::Left);
        assert!(request.validate_against(&caps).is_err());

        let mut request = static_request();
        request.zone = Some(LightingZone::Keyboard);
        assert!(request.validate_against(&caps).is_err());

        let mut request = static_request();
        request.secondary_rgb = Some(RgbColor::new(0, 0, 0));
        assert!(request.validate_against(&caps).is_err());
    }

    #[test]
    fn lighting_request_validation_rejects_unlisted_speed_and_direction() {
        let caps = test_lighting_caps();
        let mut request = static_request();
        request.mode = LightingMode::RainbowWave;
        request.primary_rgb = None;
        request.speed = Some(LightingSpeed::Other("turbo".to_string()));
        assert!(request.validate_against(&caps).is_err());

        request.speed = Some(LightingSpeed::Medium);
        request.direction = Some(LightingDirection::Down);
        assert!(request.validate_against(&caps).is_err());
    }

    #[test]
    fn legacy_lighting_state_deserializes_with_typed_defaults() {
        let state: LightingState = toml::from_str(
            r#"
backend = "sysfs-led"
device = "asus::kbd_backlight"
brightness = 2
max_brightness = 3
mode = "Static"
supports_brightness = true
supports_modes = true
supported_modes = ["Off", "Static"]
supports_rgb = false
supports_speed = false
supported_speeds = []
supported_zones = []
writable = true
status = "available"
"#,
        )
        .unwrap();

        assert_eq!(state.backend_kind, LightingBackendKind::None);
        assert_eq!(state.capabilities, LightingCaps::default());
        assert_eq!(state.secondary_rgb, None);
        assert_eq!(state.last_apply_outcome, None);
    }

    #[test]
    fn lighting_diagnostics_formats_sysfs_only_brightness_report() {
        let mut diagnostics = LightingDiagnostics::unknown();
        diagnostics.keyboard_backlight_detected = true;
        diagnostics.keyboard_backlight_backend = Some("sysfs-led".to_string());
        diagnostics.keyboard_backlight_device = Some("asus::kbd_backlight".to_string());
        diagnostics.keyboard_backlight_path =
            Some("/sys/class/leds/asus::kbd_backlight".to_string());
        diagnostics.keyboard_backlight_brightness_path =
            Some("/sys/class/leds/asus::kbd_backlight/brightness".to_string());
        diagnostics.keyboard_backlight_current_brightness = Some(0);
        diagnostics.keyboard_backlight_max_brightness = Some(3);
        diagnostics.keyboard_backlight_readable = true;
        diagnostics.keyboard_backlight_writable = true;
        diagnostics.supports_brightness = true;
        diagnostics.supports_modes = true;
        diagnostics.supported_modes = vec!["Off".to_string(), "Static".to_string()];
        diagnostics.active_mode = Some("Off".to_string());
        diagnostics.active_backend = "sysfs-led".to_string();
        diagnostics.fallback_reason = Some(
            "Keyboard brightness is available through the sysfs LED backend, but RGB colour control is not available because no Aura/RGB backend was detected."
                .to_string(),
        );

        let report = diagnostics.to_report_text();
        assert!(report.contains("Active backend: Sysfs LED keyboard backlight"));
        assert!(report.contains("RGB control: not available"));
        assert!(report.contains("Supported modes: Off, Static"));
        assert!(report.contains("asus::kbd_backlight"));
    }

    #[test]
    fn lighting_diagnostics_formats_read_only_sysfs_warning() {
        let mut diagnostics = LightingDiagnostics::unknown();
        diagnostics.keyboard_backlight_detected = true;
        diagnostics.supports_brightness = true;
        diagnostics.keyboard_backlight_readable = true;
        diagnostics.keyboard_backlight_writable = false;
        diagnostics.active_backend = "sysfs-led".to_string();
        diagnostics.permission_warning = Some(
            "Keyboard backlight brightness was detected, but the brightness file is not writable by the current user/session daemon."
                .to_string(),
        );

        let report = diagnostics.to_report_text();
        assert!(report.contains("Brightness control: read-only"));
        assert!(report.contains("brightness file is not writable"));
    }

    #[test]
    fn lighting_diagnostics_explains_asusd_without_aura() {
        let mut diagnostics = LightingDiagnostics::unknown();
        diagnostics.asusd_service_detected = true;
        diagnostics.asusd_service_name = Some("xyz.ljones.Asusd".to_string());
        diagnostics.asusd_services_checked = vec!["xyz.ljones.Asusd".to_string()];
        diagnostics.asusd_interfaces_detected =
            vec!["xyz.ljones.Asusd:/xyz/ljones:xyz.ljones.Platform".to_string()];
        diagnostics.active_backend = "sysfs-led".to_string();
        diagnostics.supports_brightness = true;
        diagnostics.fallback_reason = Some(
            "Keyboard brightness is available through the sysfs LED backend, but asusd did not expose a supported Aura/RGB keyboard interface."
                .to_string(),
        );

        let report = diagnostics.to_report_text();
        assert!(report.contains("asusd status: service detected (xyz.ljones.Asusd)"));
        assert!(report.contains("no Aura/RGB keyboard interface was found"));
    }

    #[test]
    fn lighting_diagnostics_explains_potential_unimplemented_aura_interface() {
        let mut diagnostics = LightingDiagnostics::unknown();
        diagnostics.asusd_service_detected = true;
        diagnostics.asusd_service_name = Some("xyz.ljones.Asusd".to_string());
        diagnostics.asusd_potential_aura_interfaces =
            vec!["xyz.ljones.Asusd:/xyz/ljones:xyz.ljones.Aura".to_string()];
        diagnostics.asusd_aura_interface_detected = true;
        diagnostics.asusd_rgb_methods_detected =
            vec!["xyz.ljones.Asusd:/xyz/ljones:xyz.ljones.Aura.SetLedMode".to_string()];
        diagnostics.active_backend = "none".to_string();

        let report = diagnostics.to_report_text();
        assert!(report.contains("Potential Aura interfaces"));
        assert!(report.contains("does not yet implement this interface"));
    }

    #[test]
    fn lighting_diagnostics_reports_redacted_native_identity_and_readiness() {
        let mut diagnostics = LightingDiagnostics::unknown();
        diagnostics.dmi_board_name = Some("G615JMR_G615JMR".to_string());
        diagnostics.native_aura_hid_detected = true;
        diagnostics.native_aura_hid_supported = true;
        diagnostics.native_aura_hid_devices = vec![
            LightingHidDeviceDiagnostics {
                hidraw_name: "hidraw7".to_string(),
                canonical_device_identity: Some("usb:0b05:19b6:if00".to_string()),
                vendor_id: Some("0b05".to_string()),
                product_id: Some("19b6".to_string()),
                interface_number: Some("00".to_string()),
                driver: Some("asus".to_string()),
                report_descriptor_sha256: Some("ab".repeat(32)),
                report_descriptor_bytes: Some(184),
                output_report_payload_bytes: Some(63),
                output_report_total_bytes: Some(64),
                physical_path_sha256: Some("cd".repeat(32)),
                protocol_family: Some("asus-g615jm-laptop-aura-64".to_string()),
                supported: true,
                ..LightingHidDeviceDiagnostics::default()
            },
            LightingHidDeviceDiagnostics {
                hidraw_name: "hidraw8".to_string(),
                canonical_device_identity: Some("usb:0b05:19b6:if01".to_string()),
                rejection_reasons: vec![
                    "USB interface 01 is not the verified interface 00".to_string()
                ],
                ..LightingHidDeviceDiagnostics::default()
            },
        ];
        diagnostics.helper_api_version = Some(2);
        diagnostics.helper_expected_api_version = Some(2);
        diagnostics.helper_compatible = true;
        diagnostics.helper_lighting_category_available = true;
        diagnostics.polkit_available = true;
        diagnostics.aura_alias_present = true;
        diagnostics.aura_alias_matches_selected_device = true;
        diagnostics.native_write_readiness = "ready_for_supervised_write".to_string();

        let report = diagnostics.to_report_text();
        assert!(report.contains("usb:0b05:19b6:if00"));
        assert!(report.contains("Descriptor length: 184 bytes"));
        assert!(report.contains("Helper API: detected=2, expected=2"));
        assert!(report.contains("Write readiness: ready_for_supervised_write"));
        assert!(report.contains("Physical target validation recorded: no"));
        assert!(report.contains("ASUS HID candidates: 2 (verified: 1)"));
        assert!(report.contains("Rejected because: USB interface 01"));
        assert!(!report.contains("/sys/devices/"));
    }

    #[test]
    fn incompatible_dependency_round_trips_without_becoming_ready() {
        let state = DependencyState::Incompatible;
        assert_eq!(DependencyState::parse(state.as_str()), state);
        assert!(!state.is_ready());
        assert_eq!(state.contract_status(), ContractStatus::Unsupported);
        assert_eq!(
            DependencyState::parse("future_state"),
            DependencyState::Unknown
        );
    }

    #[test]
    fn feature_access_maps_to_canonical_contract_status() {
        assert_eq!(
            FeatureAccessState::Available.contract_status(),
            ContractStatus::Available
        );
        assert_eq!(
            FeatureAccessState::MissingBackend.contract_status(),
            ContractStatus::MissingDependency
        );
        assert_eq!(
            FeatureAccessState::PermissionDenied.contract_status(),
            ContractStatus::PermissionDenied
        );
        assert_eq!(
            FeatureAccessState::TemporarilyUnavailable.contract_status(),
            ContractStatus::TransientFailure
        );
    }
}
