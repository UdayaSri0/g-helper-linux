use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use futures_util::StreamExt;
use rog_core::{
    require_authorized, validate_polkit_action, CoolingAction, CoolingObservation,
    CoolingSafetyMachine, CoolingSafetyState, CpuControlRequest, CpuPowerMode, FanCurve,
    FanCurvePolicy, FanDomain, FanInfo, FanPoint, LightingApplyRequest, LightingDirection,
    LightingMode, LightingSpeed, PrivilegedCapabilities, PrivilegedError, PrivilegedErrorCode,
    RgbColor, RogError, NATIVE_AURA_RGB_WRITES_ENABLED, POLKIT_ACTION_BATTERY_CONTROL,
    POLKIT_ACTION_CPU_CONTROL, POLKIT_ACTION_FANS_CONTROL, POLKIT_ACTION_FANS_RECOVER,
    POLKIT_ACTION_LIGHTING_CONTROL, PRIVILEGED_DBUS_INTERFACE, PRIVILEGED_DBUS_NAME,
    PRIVILEGED_DBUS_PATH,
};
use rog_providers::aura_hid::{
    encode_g615jm_effect, match_g615jm, parse_output_report_sizes, scan_native_aura_hid,
    validate_g615jm_effect_request, AuraHidIdentity, AURA_OUTPUT_REPORT_BYTES,
    G615JM_AURA_USB_INTERFACE, G615JM_REPORT_DESCRIPTOR_SHA256,
};
use rog_providers::cpu::CpuTelemetryProvider;
use rog_providers::hwmon::HwmonTelemetryProvider;
use rog_providers::kbd_backlight::KbdBacklightSysfs;
use rog_providers::power_supply::{BatteryChargeLimitControl, PowerSupplySysfsProvider};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::interval;
use tracing::{info, warn};
use zbus::message::Header;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{connection, fdo, interface, Connection, Proxy};

const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const POLKIT_NAME: &str = "org.freedesktop.PolicyKit1";
const POLKIT_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const POLKIT_INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const FAN_SAFETY_MARKER: &str = "/run/rog-helper/fan-control-active";
const LEGACY_FAN_SAFETY_MARKER_ENTRY: &str = "asus-wmi-curve";
const AURA_DEVICE_ALIAS: &str = "/dev/rog-helper-aura";
const AURA_MIN_WRITE_INTERVAL: Duration = Duration::from_millis(250);
const AURA_REPORT_TIMEOUT: Duration = Duration::from_millis(250);
const AURA_OPERATION_TIMEOUT: Duration = Duration::from_secs(1);

fn native_aura_write_policy(enabled: bool) -> Result<(), PrivilegedError> {
    if enabled {
        Ok(())
    } else {
        Err(PrivilegedError::new(
            PrivilegedErrorCode::NotSupported,
            "physical_validation_required: native Aura RGB writes are unavailable pending supervised physical validation",
        ))
    }
}
const DBUS_DAEMON_NAME: &str = "org.freedesktop.DBus";
const DBUS_DAEMON_PATH: &str = "/org/freedesktop/DBus";
const DBUS_DAEMON_INTERFACE: &str = "org.freedesktop.DBus";
const AURA_OWNER_NAMES: &[&str] = &["xyz.ljones.Asusd", "org.asuslinux.Daemon"];

#[derive(Debug, Default)]
struct NativeAuraControlState {
    last_request: Option<LightingApplyRequest>,
    last_device_generation: Option<(u64, u64)>,
    last_attempt: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuraWriteDecision {
    Duplicate,
    RateLimited,
    Proceed,
}

impl NativeAuraControlState {
    fn decide(
        &self,
        request: &LightingApplyRequest,
        generation: (u64, u64),
        now: Instant,
    ) -> AuraWriteDecision {
        if self.last_request.as_ref() == Some(request)
            && self.last_device_generation == Some(generation)
        {
            return AuraWriteDecision::Duplicate;
        }
        if self
            .last_attempt
            .is_some_and(|attempt| now.saturating_duration_since(attempt) < AURA_MIN_WRITE_INTERVAL)
        {
            return AuraWriteDecision::RateLimited;
        }
        AuraWriteDecision::Proceed
    }
}

#[derive(Debug, Clone)]
struct PrivilegedService {
    last_activity: Arc<Mutex<Instant>>,
    cpu: CpuTelemetryProvider,
    fans: HwmonTelemetryProvider,
    keyboard_backlight: Option<KbdBacklightSysfs>,
    battery_charge_limit: Option<BatteryChargeLimitControl>,
    fan_safety_marker: PathBuf,
    // Covers the recovery marker and provider writes as one transaction.
    // The guarded flag rejects pending authorized mutations after shutdown.
    fan_transaction: Arc<Mutex<bool>>,
    cooling_safety: Arc<Mutex<CoolingSafetyMachine>>,
    guardian_recovery_attempts: Arc<AtomicU8>,
    last_recovery_result: Arc<Mutex<String>>,
    native_aura: Arc<AsyncMutex<NativeAuraControlState>>,
}

impl PrivilegedService {
    fn new() -> Self {
        Self {
            last_activity: Arc::new(Mutex::new(Instant::now())),
            cpu: CpuTelemetryProvider::default(),
            fans: HwmonTelemetryProvider::default(),
            keyboard_backlight: KbdBacklightSysfs::probe_approved_asus().ok().flatten(),
            battery_charge_limit: PowerSupplySysfsProvider::default()
                .charge_limit_control()
                .ok()
                .flatten(),
            fan_safety_marker: PathBuf::from(FAN_SAFETY_MARKER),
            fan_transaction: Arc::new(Mutex::new(false)),
            cooling_safety: Arc::new(Mutex::new(CoolingSafetyMachine::default())),
            guardian_recovery_attempts: Arc::new(AtomicU8::new(0)),
            last_recovery_result: Arc::new(Mutex::new("not_run".to_string())),
            native_aura: Arc::new(AsyncMutex::new(NativeAuraControlState::default())),
        }
    }

    fn touch(&self) {
        *self.last_activity.lock().expect("activity mutex poisoned") = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        self.last_activity
            .lock()
            .expect("activity mutex poisoned")
            .elapsed()
    }
}

#[interface(name = "io.github.roghelper.Privileged1")]
impl PrivilegedService {
    fn ping(&self) -> bool {
        self.touch();
        true
    }

    fn get_version(&self) -> &str {
        self.touch();
        env!("CARGO_PKG_VERSION")
    }

    #[zbus(out_args("api_version", "categories"))]
    fn get_capabilities(&self) -> (u32, Vec<String>) {
        self.touch();
        PrivilegedCapabilities::implemented_controls().encode()
    }

    #[zbus(out_args(
        "available",
        "state",
        "recovery_armed",
        "recovery_attempts",
        "last_recovery_result"
    ))]
    fn get_fan_guardian_status(&self) -> (bool, String, bool, u64, String) {
        self.touch();
        let state = self
            .cooling_safety
            .lock()
            .map(|safety| safety.state().as_str().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        let armed = self.fan_safety_marker_exists().unwrap_or(true);
        let last_result = self
            .last_recovery_result
            .lock()
            .map(|result| result.clone())
            .unwrap_or_else(|_| "unknown".to_string());
        (
            true,
            state,
            armed,
            u64::from(self.guardian_recovery_attempts.load(Ordering::Relaxed)),
            last_result,
        )
    }

    /// Non-interactive diagnostic probe. Real control methods added later must use
    /// the same caller-derived subject with the interactive PolicyKit flag.
    async fn can_perform(
        &self,
        action: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<bool> {
        self.touch();
        validate_polkit_action(action).map_err(|error| {
            fdo::Error::InvalidArgs(format!("{}: {}", error.code.as_str(), error.message))
        })?;
        let sender = header.sender().ok_or_else(|| {
            fdo::Error::Failed("unexpected: D-Bus caller identity is unavailable".to_string())
        })?;
        check_polkit_authorization(connection, sender.as_str(), action, false).await
    }

    async fn set_cpu_turbo(
        &self,
        enabled: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        self.apply_cpu(connection, &header, CpuControlRequest::Turbo(enabled))
            .await
    }

    async fn set_cpu_power_mode(
        &self,
        mode: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let mode = CpuPowerMode::parse(mode).map_err(map_cpu_error)?;
        self.apply_cpu(connection, &header, CpuControlRequest::PowerMode(mode))
            .await
    }

    async fn set_cpu_governor(
        &self,
        governor: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        self.apply_cpu(
            connection,
            &header,
            CpuControlRequest::Governor(governor.to_string()),
        )
        .await
    }

    async fn set_cpu_epp(
        &self,
        epp: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        self.apply_cpu(connection, &header, CpuControlRequest::Epp(epp.to_string()))
            .await
    }

    async fn set_cpu_frequency_limits(
        &self,
        min_mhz: u64,
        max_mhz: u64,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let request = CpuControlRequest::FrequencyLimits {
            min_mhz: optional_u32(min_mhz, "min_mhz")?,
            max_mhz: optional_u32(max_mhz, "max_mhz")?,
        };
        self.apply_cpu(connection, &header, request).await
    }

    async fn set_cpu_core_online(
        &self,
        core_id: u64,
        online: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let core_id = u32::try_from(core_id).map_err(|_| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::InvalidInput,
                "logical CPU id does not fit into u32",
            ))
        })?;
        self.apply_cpu(
            connection,
            &header,
            CpuControlRequest::CoreOnline { core_id, online },
        )
        .await
    }

    async fn set_fan_auto(
        &self,
        fan_id: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let target = (!fan_id.trim().is_empty()).then_some(fan_id);
        if let Some(fan_id) = target {
            fan_domain(fan_id)?;
        }
        let safe_fans = self
            .fans
            .list_fans()
            .map_err(map_fan_error)?
            .into_iter()
            .filter(|fan| fan.supports_auto && fan.pwm_endpoint_verified)
            .collect::<Vec<_>>();
        if safe_fans.is_empty()
            || target.is_some_and(|fan_id| !safe_fans.iter().any(|fan| fan.id == fan_id))
        {
            return Err(map_fan_error(RogError::NotSupported(
                "fan mapping is not safe for Auto control".to_string(),
            )));
        }
        if self.fan_safety_marker_exists().map_err(map_fan_error)? {
            self.authorize_fans_noninteractive(connection, &header)
                .await?;
            return self
                .restore_fans_if_armed_for_active_session()
                .map_err(map_fan_error);
        }
        let _transaction = self.lock_fan_mutation().map_err(map_fan_error)?;
        if self.fan_safety_marker_exists().map_err(map_fan_error)? {
            drop(_transaction);
            self.authorize_fans_noninteractive(connection, &header)
                .await?;
            return self
                .restore_fans_if_armed_for_active_session()
                .map_err(map_fan_error);
        }
        let current = self.fans.list_fans().map_err(map_fan_error)?;
        if rog_core::asus_auto_request_is_reported_noop(&current, target) {
            return Ok(());
        }
        Err(map_fan_error(RogError::NotSupported(
            "routine ASUS Auto reset is unavailable unless all recognized channels report driver Auto; the kernel reset can reapply a global thermal profile. Emergency marker recovery remains available".to_string(),
        )))
    }

    async fn set_fan_curve(
        &self,
        fan_id: &str,
        points: Vec<(u8, u8)>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let curve = FanCurve {
            domain: fan_domain(fan_id)?,
            points: points
                .into_iter()
                .map(|(temp_c, duty_percent)| FanPoint {
                    temp_c,
                    duty_percent,
                })
                .collect(),
        };
        let policy = self.fans.fan_write_policy(fan_id).map_err(map_fan_error)?;
        if !policy.custom_curve_authorized {
            return Err(map_fan_error(RogError::NotSupported(format!(
                "custom fan-curve Apply is blocked: {} ({})",
                policy.explanation, policy.reason
            ))));
        }
        curve
            .validate_safe(FanCurvePolicy::verified_asus_write_for(&policy).map_err(map_fan_error)?)
            .map_err(map_fan_error)?;
        if !self
            .fans
            .list_fans()
            .map_err(map_fan_error)?
            .iter()
            .any(|fan| fan.id == fan_id && fan.supports_curve && fan.pwm_endpoint_verified)
        {
            return Err(map_fan_error(RogError::NotSupported(
                "fan mapping is not safe for curve control".to_string(),
            )));
        }
        self.authorize_fans(connection, &header).await?;
        let _transaction = self.lock_fan_mutation().map_err(map_fan_error)?;
        let supervision_ready = self.fan_supervision_ready(fan_id);
        let mut safety = self.cooling_safety.lock().map_err(|_| {
            map_fan_error(RogError::Unexpected(
                "cooling safety state is unavailable".to_string(),
            ))
        })?;
        if !safety.begin_apply(supervision_ready) {
            return Err(map_fan_error(RogError::NotSupported(
                "fan Apply requires exact hardware policy and ready temperature/RPM supervision"
                    .to_string(),
            )));
        }
        drop(safety);
        let result = self.apply_fan_curve_locked(fan_id, curve);
        let readback_verified = result.is_ok()
            && self.fan_safety_marker_exists().unwrap_or(false)
            && self.fan_supervision_ready(fan_id)
            && self
                .fans
                .get_fan_curve_readback(fan_id)
                .is_ok_and(|readback| readback.enable_mode == 1);
        let mut safety = self.cooling_safety.lock().map_err(|_| {
            map_fan_error(RogError::Unexpected(
                "cooling safety state is unavailable".to_string(),
            ))
        })?;
        if readback_verified {
            if !safety.confirm_active(true) {
                return Err(map_fan_error(RogError::Unexpected(
                    "fan safety state rejected the verified active curve".to_string(),
                )));
            }
            return Ok(());
        }
        safety.recovery_started();
        drop(safety);
        let recovery = self.restore_fans_if_armed();
        let mut safety = self.cooling_safety.lock().map_err(|_| {
            map_fan_error(RogError::Unexpected(
                "cooling safety state is unavailable".to_string(),
            ))
        })?;
        safety.recovery_result(recovery.is_ok());
        if recovery.is_err() {
            safety.lock_out();
        }
        drop(safety);
        if let Err(apply_error) = result {
            return match recovery {
                Ok(()) => Err(map_fan_error(apply_error)),
                Err(recovery_error) => Err(map_fan_error(RogError::Unexpected(format!(
                    "fan curve apply failed ({apply_error}); Auto recovery also failed ({recovery_error}) and the channel may remain active"
                )))),
            };
        }
        match recovery {
            Ok(()) => Err(map_fan_error(RogError::Unexpected(
                "fan curve activation was not confirmed by driver readback; firmware Auto was restored"
                    .to_string(),
            ))),
            Err(recovery_error) => Err(map_fan_error(RogError::Unexpected(format!(
                "fan curve activation was not confirmed; Auto recovery failed ({recovery_error}) and the recovery marker remains armed"
            )))),
        }
    }

    async fn reset_fans_to_auto(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        if !self
            .fans
            .list_fans()
            .map_err(map_fan_error)?
            .iter()
            .any(|fan| fan.supports_auto && fan.pwm_endpoint_verified)
        {
            return Err(map_fan_error(RogError::NotSupported(
                "no verified fan Auto interface is available".to_string(),
            )));
        }
        if self.fan_safety_marker_exists().map_err(map_fan_error)? {
            self.authorize_fans_noninteractive(connection, &header)
                .await?;
            return self
                .restore_fans_if_armed_for_active_session()
                .map_err(map_fan_error);
        }
        let _transaction = self.lock_fan_mutation().map_err(map_fan_error)?;
        if self.fan_safety_marker_exists().map_err(map_fan_error)? {
            drop(_transaction);
            self.authorize_fans_noninteractive(connection, &header)
                .await?;
            return self
                .restore_fans_if_armed_for_active_session()
                .map_err(map_fan_error);
        }
        let current = self.fans.list_fans().map_err(map_fan_error)?;
        if rog_core::asus_auto_request_is_reported_noop(&current, None) {
            return Ok(());
        }
        Err(map_fan_error(RogError::NotSupported(
            "routine ASUS all-channel Auto reset is unavailable unless CPU, GPU, and Mid all report driver Auto; the kernel reset can reapply a global thermal profile. Emergency marker recovery remains available".to_string(),
        )))
    }

    /// Fail-safe recovery never opens an authentication prompt and can only
    /// return channels recorded in this helper's root-owned marker to Auto.
    /// The packaged policy permits this action only to an active local session.
    async fn recover_fans_if_armed(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        self.authorize_fans_noninteractive(connection, &header)
            .await?;
        self.restore_fans_if_armed_for_active_session()
            .map_err(map_fan_error)
    }

    async fn set_keyboard_backlight_brightness(
        &self,
        level: u64,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let level = u32::try_from(level).map_err(|_| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::InvalidInput,
                "keyboard brightness does not fit into u32",
            ))
        })?;
        let keyboard = self.keyboard_backlight.as_ref().ok_or_else(|| {
            map_lighting_error(RogError::NotSupported(
                "approved ASUS keyboard backlight endpoint was not found".to_string(),
            ))
        })?;
        keyboard
            .validate_brightness(level)
            .map_err(map_lighting_error)?;
        self.authorize_lighting(connection, &header).await?;
        keyboard
            .set_approved_brightness(level)
            .map_err(map_lighting_error)
    }

    /// Apply one validated factory Aura effect to the single verified target.
    ///
    /// No device path, report ID, command ID, zone, or packet bytes cross D-Bus.
    // The five scalar effect fields are intentionally separate in the stable
    // D-Bus ABI; the remaining parameters are zbus-injected call context.
    #[allow(clippy::too_many_arguments)]
    async fn set_aura_effect(
        &self,
        mode: &str,
        primary_rgb_hex: &str,
        secondary_rgb_hex: &str,
        speed: &str,
        direction: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<bool> {
        native_aura_write_policy(NATIVE_AURA_RGB_WRITES_ENABLED).map_err(map_privileged_error)?;
        let request =
            parse_native_aura_request(mode, primary_rgb_hex, secondary_rgb_hex, speed, direction)
                .map_err(map_lighting_error)?;
        let reports = encode_g615jm_effect(&request).map_err(map_lighting_error)?;

        reject_if_asusd_owned(connection).await?;
        require_single_supported_aura_device().map_err(map_lighting_error)?;
        self.authorize_lighting(connection, &header).await?;

        let mut state = self.native_aura.lock().await;
        reject_if_asusd_owned(connection).await?;
        let (file, generation) = open_and_validate_aura_device().map_err(map_lighting_error)?;

        let now = Instant::now();
        match state.decide(&request, generation, now) {
            AuraWriteDecision::Duplicate => return Ok(false),
            AuraWriteDecision::RateLimited => {
                return Err(map_lighting_error(RogError::TemporarilyUnavailable(
                    "Aura lighting requests are limited to one distinct update every 250 ms"
                        .to_string(),
                )))
            }
            AuraWriteDecision::Proceed => {}
        }
        state.last_attempt = Some(now);

        let operation_started = Instant::now();
        for report in reports.ordered() {
            reject_if_asusd_owned(connection).await?;
            write_aura_report(&file, report, operation_started).map_err(map_lighting_error)?;
        }
        state.last_request = Some(request);
        state.last_device_generation = Some(generation);
        Ok(true)
    }

    async fn set_battery_charge_limit(
        &self,
        limit: u64,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<u64> {
        let limit = u8::try_from(limit).map_err(|_| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::InvalidInput,
                "battery charge limit does not fit into u8",
            ))
        })?;
        let limit = rog_core::BatteryLimitPercent(limit)
            .validate_control()
            .map_err(map_battery_error)?;
        let control = self.battery_charge_limit.as_ref().ok_or_else(|| {
            map_battery_error(RogError::NotSupported(
                "standard battery charge-limit endpoint was not found".to_string(),
            ))
        })?;
        control.read_limit().map_err(map_battery_error)?;
        self.authorize_battery(connection, &header).await?;
        control
            .set_limit(limit)
            .map(|actual| u64::from(actual.0))
            .map_err(map_battery_error)
    }
}

impl PrivilegedService {
    fn apply_fan_curve_locked(&self, fan_id: &str, curve: FanCurve) -> rog_core::RogResult<()> {
        self.fans.set_fan_curve_with_hooks(
            fan_id,
            curve,
            || self.mark_fan_control_active(fan_id),
            || self.disarm_fan_channel(fan_id),
        )
    }

    fn fan_supervision_ready(&self, fan_id: &str) -> bool {
        // The current hwmon provider timestamps collection in userspace but
        // exposes no source-side sample timestamp/validity contract. A fresh
        // read of cached sysfs data is insufficient for custom control.
        if !hwmon_source_sample_age_verified() {
            return false;
        }
        let Ok(policy) = self.fans.fan_write_policy(fan_id) else {
            return false;
        };
        if !policy.custom_curve_authorized
            || policy.terminal_temperature_c.is_none()
            || policy.high_temperature_c.is_none()
            || policy.minimum_active_rpm.is_none()
            || policy.sensor_minimum_temperature_c.is_none()
            || policy.temperature_sensor_id.is_none()
        {
            return false;
        }
        let temperature = policy
            .temperature_sensor_id
            .as_deref()
            .and_then(|sensor_id| {
                self.fans
                    .read_safety_temperatures()
                    .ok()?
                    .get(sensor_id)
                    .copied()
            });
        temperature.is_some_and(|value| {
            value.is_finite()
                && policy
                    .sensor_minimum_temperature_c
                    .is_some_and(|minimum| (f32::from(minimum)..=150.0).contains(&value))
        }) && self.fans.list_fans().ok().is_some_and(|fans| {
            fans.iter().any(|fan| {
                fan.id == fan_id
                    && fan.supports_curve
                    && fan.rpm_readable
                    && fan.current_rpm.is_some()
                    && fan.freshness == "fresh"
            })
        })
    }

    fn fan_guardian_observation(&self) -> CoolingObservation {
        let armed = match read_fan_safety_marker(&self.fan_safety_marker) {
            Ok(armed) => armed,
            Err(_) => return unknown_active_cooling_observation(),
        };
        if armed.is_empty() {
            return evaluate_fan_guardian_observation(&[], None, None, None, false);
        }
        let sampled_at = Instant::now();
        let fans = self.fans.list_fans().ok();
        let temperatures = self.fans.read_safety_temperatures().ok();
        evaluate_fan_guardian_observation(
            &armed,
            fans.as_deref(),
            temperatures.as_ref(),
            Some(sampled_at.elapsed()),
            false, // hwmon read time is known; source-side update age is not.
        )
    }
}

fn hwmon_source_sample_age_verified() -> bool {
    false
}

fn unknown_active_cooling_observation() -> CoolingObservation {
    CoolingObservation {
        custom_active: true,
        identity_verified: false,
        suspended: false,
        sample_age: None,
        source_age_verified: false,
        temperatures_available: false,
        terminal_temperature_reached: false,
        fan_rpm_available: false,
        fan_stall_detected: false,
        cooling_expected: true,
    }
}

fn evaluate_fan_guardian_observation(
    armed: &[String],
    fans: Option<&[FanInfo]>,
    temperatures: Option<&std::collections::BTreeMap<String, f32>>,
    sample_age: Option<Duration>,
    source_age_verified: bool,
) -> CoolingObservation {
    if armed.is_empty() {
        return CoolingObservation {
            custom_active: false,
            identity_verified: true,
            suspended: false,
            sample_age: None,
            source_age_verified: false,
            temperatures_available: false,
            terminal_temperature_reached: false,
            fan_rpm_available: false,
            fan_stall_detected: false,
            cooling_expected: false,
        };
    }

    // Identity/value validity is distinct from source-side sample freshness.
    // The state machine debounces the latter while still failing closed on
    // missing identity or malformed values.
    let mut valid = fans.is_some() && temperatures.is_some();
    let mut temperatures_available = temperatures.is_some();
    let mut rpm_available = true;
    let mut terminal_crossed = false;
    let mut stall_detected = false;
    let mut cooling_expected = false;
    let mut terminal_limit = None;
    for fan_id in armed {
        let fan = fans.and_then(|fans| fans.iter().find(|fan| fan.id == *fan_id));
        let Some(fan) = fan else {
            valid = false;
            temperatures_available = false;
            continue;
        };
        let policy = &fan.fan_write_policy;
        {
            if policy.state != rog_core::FanWriteSupportState::VerifiedWrite {
                valid = false;
                temperatures_available = false;
                continue;
            }
            let Some(limit) = policy.terminal_temperature_c else {
                valid = false;
                temperatures_available = false;
                continue;
            };
            let (Some(high_temperature), Some(minimum_rpm), Some(minimum_sensor_temperature)) = (
                policy.high_temperature_c,
                policy.minimum_active_rpm,
                policy.sensor_minimum_temperature_c,
            ) else {
                valid = false;
                temperatures_available = false;
                continue;
            };
            let Some(sensor_id) = policy.temperature_sensor_id.as_deref() else {
                valid = false;
                temperatures_available = false;
                continue;
            };
            if !policy.custom_curve_authorized || !policy.physical_validation_recorded {
                valid = false;
            }
            let temperature = temperatures.and_then(|samples| samples.get(sensor_id).copied());
            let observed_temperature = match temperature {
                Some(value)
                    if value.is_finite()
                        && (f32::from(minimum_sensor_temperature)..=150.0).contains(&value) =>
                {
                    terminal_crossed |= value >= f32::from(limit);
                    Some(value)
                }
                _ => {
                    valid = false;
                    temperatures_available = false;
                    None
                }
            };
            if !fan.supports_curve
                || fan.mapping_confidence != rog_core::FanMappingConfidence::HardwareLabel
                || !fan
                    .curve_readback
                    .as_ref()
                    .is_some_and(|readback| readback.enable_mode == 1)
            {
                valid = false;
            }
            let fresh_rpm =
                fan.rpm_readable && fan.current_rpm.is_some() && fan.freshness == "fresh";
            rpm_available &= fresh_rpm;
            let fan_needs_cooling =
                observed_temperature.is_some_and(|value| value >= f32::from(high_temperature));
            if fan_needs_cooling {
                cooling_expected = true;
            }
            stall_detected |= rog_core::fan_stall_detected(
                fan.current_rpm,
                Some(minimum_rpm),
                observed_temperature,
                Some(high_temperature),
            );
            terminal_limit = Some(terminal_limit.map_or(limit, |value: u8| value.min(limit)));
        }
    }
    valid &= rpm_available && terminal_limit.is_some();
    CoolingObservation {
        custom_active: true,
        identity_verified: valid,
        suspended: false,
        sample_age,
        source_age_verified,
        temperatures_available,
        terminal_temperature_reached: temperatures_available && terminal_crossed,
        fan_rpm_available: rpm_available,
        fan_stall_detected: stall_detected,
        cooling_expected,
    }
}

impl PrivilegedService {
    fn run_fan_guardian(&self) {
        let observation = self.fan_guardian_observation();
        let (action, state) = self
            .cooling_safety
            .lock()
            .map(|mut safety| (safety.observe(observation), safety.state()))
            .unwrap_or((
                CoolingAction::RestoreFirmwareAuto,
                CoolingSafetyState::RecoveryRequired,
            ));
        let attempts = self.guardian_recovery_attempts.load(Ordering::Relaxed);
        let retry = state == CoolingSafetyState::RecoveryFailed && attempts < 3;
        if action != CoolingAction::RestoreFirmwareAuto && !retry {
            return;
        }
        warn!("thermal guardian requested firmware Auto recovery");
        let attempts = self
            .guardian_recovery_attempts
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        let recovery = self.restore_fans_if_armed();
        if let Ok(mut safety) = self.cooling_safety.lock() {
            if recovery.is_ok() {
                safety.recovery_result(true);
            } else {
                safety.recovery_started();
                safety.recovery_result(false);
            }
            if recovery.is_err() && attempts >= 3 {
                safety.lock_out();
            }
        }
        if let Err(error) = recovery {
            self.set_last_recovery_result("failed_marker_retained");
            warn!("thermal guardian recovery failed; marker retained and fan writes locked out: {error}");
        }
    }

    async fn authorize_battery(
        &self,
        connection: &Connection,
        header: &Header<'_>,
    ) -> fdo::Result<()> {
        self.touch();
        let sender = header.sender().ok_or_else(|| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::Unexpected,
                "D-Bus caller identity is unavailable",
            ))
        })?;
        let authorized = check_polkit_authorization(
            connection,
            sender.as_str(),
            POLKIT_ACTION_BATTERY_CONTROL,
            true,
        )
        .await?;
        require_authorized(authorized).map_err(map_privileged_error)
    }

    async fn authorize_lighting(
        &self,
        connection: &Connection,
        header: &Header<'_>,
    ) -> fdo::Result<()> {
        self.touch();
        let sender = header.sender().ok_or_else(|| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::Unexpected,
                "D-Bus caller identity is unavailable",
            ))
        })?;
        let authorized = check_polkit_authorization(
            connection,
            sender.as_str(),
            POLKIT_ACTION_LIGHTING_CONTROL,
            true,
        )
        .await?;
        require_authorized(authorized).map_err(map_privileged_error)
    }

    async fn authorize_fans(
        &self,
        connection: &Connection,
        header: &Header<'_>,
    ) -> fdo::Result<()> {
        self.touch();
        let sender = header.sender().ok_or_else(|| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::Unexpected,
                "D-Bus caller identity is unavailable",
            ))
        })?;
        let authorized = check_polkit_authorization(
            connection,
            sender.as_str(),
            POLKIT_ACTION_FANS_CONTROL,
            true,
        )
        .await?;
        require_authorized(authorized).map_err(map_privileged_error)
    }

    async fn authorize_fans_noninteractive(
        &self,
        connection: &Connection,
        header: &Header<'_>,
    ) -> fdo::Result<()> {
        self.touch();
        let sender = header.sender().ok_or_else(|| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::Unexpected,
                "D-Bus caller identity is unavailable",
            ))
        })?;
        let authorized = check_polkit_authorization(
            connection,
            sender.as_str(),
            POLKIT_ACTION_FANS_RECOVER,
            false,
        )
        .await?;
        require_authorized(authorized).map_err(map_privileged_error)
    }

    fn mark_fan_control_active(&self, fan_id: &str) -> rog_core::RogResult<()> {
        write_fan_safety_marker(&self.fan_safety_marker, fan_id)
    }

    fn disarm_fan_channel(&self, fan_id: &str) -> rog_core::RogResult<()> {
        let mut armed = read_fan_safety_marker(&self.fan_safety_marker)?;
        armed.retain(|id| id != fan_id);
        let result = if armed.is_empty() {
            self.clear_fan_safety_marker()
        } else {
            write_fan_safety_marker_ids(&self.fan_safety_marker, &armed)
        };
        if result.is_ok() && armed.is_empty() {
            self.mark_driver_reported_auto();
        }
        result
    }

    fn mark_driver_reported_auto(&self) {
        self.guardian_recovery_attempts.store(0, Ordering::Relaxed);
        self.set_last_recovery_result("driver_reported_auto");
        if let Ok(mut safety) = self.cooling_safety.lock() {
            safety.recovery_result(true);
        }
    }

    fn set_last_recovery_result(&self, result: &str) {
        if let Ok(mut current) = self.last_recovery_result.lock() {
            *current = result.to_string();
        }
    }

    fn clear_fan_safety_marker(&self) -> rog_core::RogResult<()> {
        clear_fan_safety_marker_path(&self.fan_safety_marker)
    }

    fn fan_safety_marker_exists(&self) -> rog_core::RogResult<bool> {
        match fs::symlink_metadata(&self.fan_safety_marker) {
            Ok(metadata) if metadata.file_type().is_file() => Ok(true),
            Ok(_) => Err(RogError::Unexpected(
                "fan fail-safe marker has an unexpected file type".to_string(),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(RogError::Unexpected(
                "fan fail-safe marker metadata is unavailable".to_string(),
            )),
        }
    }

    fn restore_fans_if_armed(&self) -> rog_core::RogResult<()> {
        let _transaction = self.lock_fan_transaction()?;
        if !self.fan_safety_marker_exists()? {
            return Ok(());
        }
        self.restore_fans_if_armed_unlocked()?;
        self.mark_driver_reported_auto();
        Ok(())
    }

    fn restore_fans_if_armed_for_active_session(&self) -> rog_core::RogResult<()> {
        let _transaction = self.lock_fan_transaction()?;
        validate_active_session_fan_recovery_scope(&read_fan_safety_marker(
            &self.fan_safety_marker,
        )?)?;
        self.restore_fans_if_armed_unlocked()?;
        self.mark_driver_reported_auto();
        Ok(())
    }

    fn lock_fan_transaction(&self) -> rog_core::RogResult<std::sync::MutexGuard<'_, bool>> {
        self.fan_transaction
            .lock()
            .map_err(|_| RogError::Unexpected("fan transaction lock is unavailable".to_string()))
    }

    fn lock_fan_mutation(&self) -> rog_core::RogResult<std::sync::MutexGuard<'_, bool>> {
        let transaction = self.lock_fan_transaction()?;
        if *transaction {
            return Err(RogError::TemporarilyUnavailable(
                "privileged helper is shutting down; fan mutation was not applied".to_string(),
            ));
        }
        Ok(transaction)
    }

    fn shutdown_fans(&self) -> rog_core::RogResult<()> {
        let mut transaction = self.lock_fan_transaction()?;
        *transaction = true;
        // Keep the shutdown gate closed even when recovery fails, preserving
        // the marker for the next helper start.
        self.restore_fans_if_armed_unlocked()
    }

    // Caller holds fan_transaction; separate helper avoids recursive locking
    // during rollback or Auto restoration.
    fn restore_fans_if_armed_unlocked(&self) -> rog_core::RogResult<()> {
        if !self.fan_safety_marker_exists()? {
            return Ok(());
        }
        let armed = read_fan_safety_marker(&self.fan_safety_marker)?;
        let available = self.fans.list_fans()?;
        let legacy = armed.iter().any(|id| id == LEGACY_FAN_SAFETY_MARKER_ENTRY);
        if legacy {
            self.fans.recover_fans_to_auto(None)?;
        } else {
            validate_armed_fans_available(&armed, &available)?;
            for fan_id in &armed {
                self.fans.recover_fans_to_auto(Some(fan_id))?;
            }
        }
        let after = self.fans.list_fans()?;
        let expected = if legacy {
            available
                .iter()
                .filter(|fan| fan.supports_auto && fan.pwm_endpoint_verified)
                .map(|fan| fan.id.clone())
                .collect::<Vec<_>>()
        } else {
            armed
        };
        if !fan_auto_readback_confirmed(&expected, &after) {
            return Err(RogError::Unexpected(
                "fan Auto command completed but driver readback did not confirm every recorded channel; recovery marker retained"
                    .to_string(),
            ));
        }
        clear_fan_safety_marker_path(&self.fan_safety_marker)
    }

    async fn apply_cpu(
        &self,
        connection: &Connection,
        header: &Header<'_>,
        request: CpuControlRequest,
    ) -> fdo::Result<()> {
        self.touch();
        self.cpu.validate_control(&request).map_err(map_cpu_error)?;
        let sender = header.sender().ok_or_else(|| {
            map_privileged_error(PrivilegedError::new(
                PrivilegedErrorCode::Unexpected,
                "D-Bus caller identity is unavailable",
            ))
        })?;
        let authorized = check_polkit_authorization(
            connection,
            sender.as_str(),
            POLKIT_ACTION_CPU_CONTROL,
            true,
        )
        .await?;
        require_authorized(authorized).map_err(map_privileged_error)?;
        self.cpu.apply_control(&request).map_err(map_cpu_error)
    }
}

fn clear_fan_safety_marker_path(path: &std::path::Path) -> rog_core::RogResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(RogError::Unexpected(
            "could not clear the fan fail-safe marker".to_string(),
        )),
    }
}

#[cfg(test)]
fn restore_fan_safety_marker<F>(
    path: &std::path::Path,
    available: &[FanInfo],
    mut set_auto: F,
) -> rog_core::RogResult<()>
where
    F: FnMut(Option<&str>) -> rog_core::RogResult<()>,
{
    let armed = read_fan_safety_marker(path)?;
    if armed.is_empty() {
        return Err(RogError::Unexpected(
            "fan fail-safe marker contains no valid armed channels".to_string(),
        ));
    }
    if armed.iter().any(|id| id == LEGACY_FAN_SAFETY_MARKER_ENTRY) {
        set_auto(None)?;
        return clear_fan_safety_marker_path(path);
    }
    validate_armed_fans_available(&armed, available)?;
    let mut failures = Vec::new();
    for fan_id in &armed {
        if let Err(error) = set_auto(Some(fan_id)) {
            failures.push(format!("{fan_id}: {error}"));
        }
    }
    if !failures.is_empty() {
        return Err(RogError::Unexpected(format!(
            "fan fail-safe recovery failed for {}",
            failures.join("; ")
        )));
    }
    clear_fan_safety_marker_path(path)
}

fn validate_active_session_fan_recovery_scope(armed: &[String]) -> rog_core::RogResult<()> {
    if armed.iter().any(|id| id == LEGACY_FAN_SAFETY_MARKER_ENTRY) {
        return Err(RogError::NotSupported(
            "legacy fan recovery requires the helper lifecycle recovery path".to_string(),
        ));
    }
    Ok(())
}

fn write_fan_safety_marker(path: &std::path::Path, fan_id: &str) -> rog_core::RogResult<()> {
    if !is_safe_fan_id(fan_id) {
        return Err(RogError::InvalidInput(
            "fan fail-safe marker rejected an unsafe fan id".to_string(),
        ));
    }
    let mut armed = read_fan_safety_marker(path)?;
    if !armed.iter().any(|id| id == fan_id) {
        armed.push(fan_id.to_string());
    }
    write_fan_safety_marker_ids(path, &armed)
}

fn write_fan_safety_marker_ids(
    path: &std::path::Path,
    armed: &[String],
) -> rog_core::RogResult<()> {
    let mut armed = armed.to_vec();
    armed.sort();
    armed.dedup();
    if armed.is_empty()
        || armed
            .iter()
            .any(|id| !is_safe_fan_id(id) && id != LEGACY_FAN_SAFETY_MARKER_ENTRY)
    {
        return Err(RogError::InvalidInput(
            "fan fail-safe marker requires approved semantic fan ids".to_string(),
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        RogError::Unexpected("fan fail-safe marker has no parent directory".to_string())
    })?;
    let parent_metadata = fs::symlink_metadata(parent).map_err(|_| {
        RogError::Unexpected("fan fail-safe runtime directory is unavailable".to_string())
    })?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.file_type().is_dir() {
        return Err(RogError::Unexpected(
            "fan fail-safe runtime directory has an unexpected file type".to_string(),
        ));
    }

    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => {
            return Err(RogError::Unexpected(
                "fan fail-safe marker has an unexpected file type".to_string(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(RogError::Unexpected(
                "fan fail-safe marker metadata is unavailable".to_string(),
            ));
        }
    }
    let temporary = parent.join(format!(".fan-control-active.tmp-{}", std::process::id()));
    let mut marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(|_| RogError::Unexpected("could not arm the fan fail-safe marker".to_string()))?;
    if marker
        .write_all(format!("{}\n", armed.join("\n")).as_bytes())
        .and_then(|()| marker.sync_all())
        .is_err()
    {
        let _ = fs::remove_file(&temporary);
        return Err(RogError::Unexpected(
            "could not durably arm the fan fail-safe marker".to_string(),
        ));
    }
    drop(marker);
    if fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(RogError::Unexpected(
            "could not atomically install the fan fail-safe marker".to_string(),
        ));
    }
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| RogError::Unexpected("could not sync the fan fail-safe marker".to_string()))
}

fn read_fan_safety_marker(path: &std::path::Path) -> rog_core::RogResult<Vec<String>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => {
            return Err(RogError::Unexpected(
                "fan fail-safe marker has an unexpected file type".to_string(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => {
            return Err(RogError::Unexpected(
                "fan fail-safe marker metadata is unavailable".to_string(),
            ));
        }
    }
    let contents = fs::read_to_string(path)
        .map_err(|_| RogError::Unexpected("could not read the fan fail-safe marker".to_string()))?;
    let armed = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if armed
        .iter()
        .any(|id| !is_safe_fan_id(id) && id != LEGACY_FAN_SAFETY_MARKER_ENTRY)
    {
        return Err(RogError::Unexpected(
            "fan fail-safe marker contains an unsafe fan id".to_string(),
        ));
    }
    Ok(armed)
}

fn is_safe_fan_id(fan_id: &str) -> bool {
    matches!(fan_id, "asus-wmi:cpu" | "asus-wmi:gpu" | "asus-wmi:mid")
}

fn validate_armed_fans_available(
    armed: &[String],
    available: &[FanInfo],
) -> rog_core::RogResult<()> {
    for fan_id in armed {
        if !available
            .iter()
            .any(|fan| fan.id == *fan_id && fan.supports_auto && fan.pwm_endpoint_verified)
        {
            return Err(RogError::TemporarilyUnavailable(format!(
                "armed fan channel {fan_id} is not currently available for Auto recovery"
            )));
        }
    }
    Ok(())
}

fn fan_auto_readback_confirmed(armed: &[String], fans: &[FanInfo]) -> bool {
    !armed.is_empty()
        && armed.iter().all(|fan_id| {
            fans.iter().any(|fan| {
                fan.id == *fan_id
                    && fan
                        .curve_readback
                        .as_ref()
                        .is_some_and(|readback| readback.enable_mode == 2)
            })
        })
}

fn fan_domain(fan_id: &str) -> fdo::Result<FanDomain> {
    match fan_id {
        "asus-wmi:cpu" => Ok(FanDomain::Cpu),
        "asus-wmi:gpu" => Ok(FanDomain::Gpu),
        "asus-wmi:mid" => Ok(FanDomain::Mid),
        _ => Err(fdo::Error::InvalidArgs(
            "invalid_input: unknown or unsafe fan id".to_string(),
        )),
    }
}

fn optional_u32(value: u64, field: &str) -> fdo::Result<Option<u32>> {
    if value == 0 {
        return Ok(None);
    }
    u32::try_from(value).map(Some).map_err(|_| {
        map_privileged_error(PrivilegedError::new(
            PrivilegedErrorCode::InvalidInput,
            format!("{field} does not fit into u32"),
        ))
    })
}

fn map_cpu_error(error: RogError) -> fdo::Error {
    let privileged = match error {
        RogError::NotSupported(_) => PrivilegedError::new(
            PrivilegedErrorCode::NotSupported,
            "the requested CPU control is not supported by this hardware",
        ),
        RogError::InvalidInput(message) => {
            PrivilegedError::new(PrivilegedErrorCode::InvalidInput, message)
        }
        RogError::TemporarilyUnavailable(_) => PrivilegedError::new(
            PrivilegedErrorCode::HardwareUnavailable,
            "the requested CPU control is temporarily unavailable",
        ),
        RogError::PermissionDenied(_) => PrivilegedError::new(
            PrivilegedErrorCode::PermissionDenied,
            "the privileged CPU endpoint could not be written",
        ),
        RogError::DependencyMissing(_) => PrivilegedError::new(
            PrivilegedErrorCode::BackendFailure,
            "a required CPU backend is unavailable",
        ),
        RogError::TransientFailure(_) | RogError::Unexpected(_) => PrivilegedError::new(
            PrivilegedErrorCode::BackendFailure,
            "the privileged CPU backend failed",
        ),
    };
    map_privileged_error(privileged)
}

fn map_fan_error(error: RogError) -> fdo::Error {
    let privileged = match error {
        RogError::NotSupported(_) => PrivilegedError::new(
            PrivilegedErrorCode::NotSupported,
            "the requested fan control is not safely supported by this hardware",
        ),
        RogError::InvalidInput(message) => {
            PrivilegedError::new(PrivilegedErrorCode::InvalidInput, message)
        }
        RogError::PermissionDenied(_) => PrivilegedError::new(
            PrivilegedErrorCode::PermissionDenied,
            "the verified fan endpoint could not be written",
        ),
        RogError::TemporarilyUnavailable(message) => {
            PrivilegedError::new(PrivilegedErrorCode::HardwareUnavailable, message)
        }
        RogError::DependencyMissing(_) => PrivilegedError::new(
            PrivilegedErrorCode::BackendFailure,
            "the verified fan backend is unavailable",
        ),
        RogError::TransientFailure(message) => {
            PrivilegedError::new(PrivilegedErrorCode::BackendFailure, message)
        }
        RogError::Unexpected(message) => {
            PrivilegedError::new(PrivilegedErrorCode::Unexpected, message)
        }
    };
    map_privileged_error(privileged)
}

fn parse_native_aura_request(
    mode: &str,
    primary_rgb_hex: &str,
    secondary_rgb_hex: &str,
    speed: &str,
    direction: &str,
) -> rog_core::RogResult<LightingApplyRequest> {
    let mode =
        match mode {
            "static" => LightingMode::Static,
            "breathe" => LightingMode::Breathe,
            "rainbow-cycle" => LightingMode::RainbowCycle,
            "rainbow-wave" => LightingMode::RainbowWave,
            "pulse" => LightingMode::Pulse,
            _ => return Err(RogError::InvalidInput(
                "native Aura mode must be static, breathe, rainbow-cycle, rainbow-wave, or pulse"
                    .to_string(),
            )),
        };
    let parse_colour = |value: &str, field: &str| -> rog_core::RogResult<Option<RgbColor>> {
        if value.is_empty() {
            return Ok(None);
        }
        if value.len() != 7 || !value.starts_with('#') {
            return Err(RogError::InvalidInput(format!(
                "{field} must be empty or use exact #RRGGBB form"
            )));
        }
        RgbColor::parse_hex(value).map(Some)
    };
    let speed = match speed {
        "" => None,
        "slow" => Some(LightingSpeed::Slow),
        "medium" => Some(LightingSpeed::Medium),
        "fast" => Some(LightingSpeed::Fast),
        _ => {
            return Err(RogError::InvalidInput(
                "native Aura speed must be empty, slow, medium, or fast".to_string(),
            ))
        }
    };
    let direction = match direction {
        "" => None,
        "right" => Some(LightingDirection::Right),
        "left" => Some(LightingDirection::Left),
        "up" => Some(LightingDirection::Up),
        "down" => Some(LightingDirection::Down),
        _ => {
            return Err(RogError::InvalidInput(
                "native Aura direction must be empty, right, left, up, or down".to_string(),
            ))
        }
    };
    let request = LightingApplyRequest {
        mode,
        primary_rgb: parse_colour(primary_rgb_hex, "primary_rgb_hex")?,
        secondary_rgb: parse_colour(secondary_rgb_hex, "secondary_rgb_hex")?,
        brightness: None,
        speed,
        direction,
        zone: None,
        apply_to_all: false,
    };
    validate_g615jm_effect_request(&request)?;
    Ok(request)
}

async fn reject_if_asusd_owned(connection: &Connection) -> fdo::Result<()> {
    let bus = Proxy::new(
        connection,
        DBUS_DAEMON_NAME,
        DBUS_DAEMON_PATH,
        DBUS_DAEMON_INTERFACE,
    )
    .await
    .map_err(|error| {
        map_lighting_error(RogError::TemporarilyUnavailable(format!(
            "could not check ASUS lighting ownership: {error}"
        )))
    })?;
    for name in AURA_OWNER_NAMES {
        let owned: bool = bus.call("NameHasOwner", &(*name,)).await.map_err(|error| {
            map_lighting_error(RogError::TemporarilyUnavailable(format!(
                "could not check whether {name} owns the Aura device: {error}"
            )))
        })?;
        if owned {
            return Err(map_lighting_error(RogError::TemporarilyUnavailable(
                format!(
                    "native Aura HID is suppressed because {name} is active and may own the device"
                ),
            )));
        }
    }
    Ok(())
}

fn require_single_supported_aura_device() -> rog_core::RogResult<()> {
    let scan = scan_native_aura_hid();
    let supported = scan
        .devices
        .iter()
        .filter(|device| device.protocol.is_some())
        .collect::<Vec<_>>();
    validate_supported_aura_count(supported.len())?;
    if supported[0].diagnostics.driver.as_deref() != Some("asus") {
        return Err(RogError::NotSupported(
            "the verified Aura HID interface is not bound to the expected ASUS HID driver"
                .to_string(),
        ));
    }
    Ok(())
}

fn validate_supported_aura_count(count: usize) -> rog_core::RogResult<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(RogError::NotSupported(format!(
            "native Aura requires exactly one verified G615JM HID interface; found {count}"
        )))
    }
}

#[repr(C)]
#[derive(Default)]
struct HidrawDevInfo {
    bustype: u32,
    vendor: i16,
    product: i16,
}

#[repr(C)]
struct HidrawReportDescriptor {
    size: u32,
    value: [u8; 4096],
}

impl Default for HidrawReportDescriptor {
    fn default() -> Self {
        Self {
            size: 0,
            value: [0; 4096],
        }
    }
}

const HIDIOCGRDESCSIZE: libc::c_ulong = 0x8004_4801;
const HIDIOCGRDESC: libc::c_ulong = 0x9004_4802;
const HIDIOCGRAWINFO: libc::c_ulong = 0x8008_4803;
const BUS_USB: u32 = 0x03;

fn open_and_validate_aura_device() -> rog_core::RogResult<(File, (u64, u64))> {
    let scan = scan_native_aura_hid();
    let supported = scan
        .devices
        .iter()
        .filter(|device| device.protocol.is_some())
        .collect::<Vec<_>>();
    if supported.len() != 1 {
        return Err(RogError::NotSupported(format!(
            "native Aura requires exactly one verified HID interface; found {}",
            supported.len()
        )));
    }
    let device = supported[0];
    if device.diagnostics.driver.as_deref() != Some("asus") {
        return Err(RogError::NotSupported(
            "Aura HID driver identity changed before write".to_string(),
        ));
    }
    let hidraw_name = &device.diagnostics.hidraw_name;
    let sysfs_entry = PathBuf::from("/sys/class/hidraw").join(hidraw_name);
    let dev_numbers = fs::read_to_string(sysfs_entry.join("dev")).map_err(|error| {
        RogError::TemporarilyUnavailable(format!("could not read Aura hidraw dev_t: {error}"))
    })?;
    let (major, minor) = dev_numbers.trim().split_once(':').ok_or_else(|| {
        RogError::Unexpected("Aura hidraw dev_t has an invalid format".to_string())
    })?;
    let major = major
        .parse::<u64>()
        .map_err(|error| RogError::Unexpected(format!("Aura hidraw major is invalid: {error}")))?;
    let minor = minor
        .parse::<u64>()
        .map_err(|error| RogError::Unexpected(format!("Aura hidraw minor is invalid: {error}")))?;
    let expected_rdev = libc::makedev(major as _, minor as _);
    let sysfs_inode = fs::metadata(sysfs_entry.join("device"))
        .map_err(|error| {
            RogError::TemporarilyUnavailable(format!(
                "could not stat the Aura HID sysfs device: {error}"
            ))
        })?
        .ino();

    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(AURA_DEVICE_ALIAS)
        .map_err(|error| {
            RogError::PermissionDenied(format!(
                "could not open the root-only Aura device alias {AURA_DEVICE_ALIAS}: {error}"
            ))
        })?;
    let metadata = file.metadata().map_err(|error| {
        RogError::TemporarilyUnavailable(format!("could not stat the opened Aura device: {error}"))
    })?;
    if metadata.rdev() != expected_rdev {
        return Err(RogError::NotSupported(
            "the Aura device alias does not reference the verified hidraw interface".to_string(),
        ));
    }

    revalidate_open_aura_fd(
        &file,
        scan.board_name.as_deref().unwrap_or(""),
        device.diagnostics.driver.as_deref(),
    )?;
    Ok((file, (metadata.rdev(), sysfs_inode)))
}

fn revalidate_open_aura_fd(
    file: &File,
    board_name: &str,
    driver: Option<&str>,
) -> rog_core::RogResult<()> {
    let fd = file.as_raw_fd();
    let mut info = HidrawDevInfo::default();
    let mut descriptor_size: libc::c_int = 0;
    // SAFETY: each ioctl is the Linux hidraw read-only query for the declared,
    // correctly sized output structure and the file descriptor remains open.
    let info_result = unsafe { libc::ioctl(fd, HIDIOCGRAWINFO, &mut info) };
    // SAFETY: see the safety note above; this writes one c_int.
    let size_result = unsafe { libc::ioctl(fd, HIDIOCGRDESCSIZE, &mut descriptor_size) };
    if info_result < 0 || size_result < 0 {
        return Err(RogError::NotSupported(
            "the opened Aura alias is not a queryable hidraw device".to_string(),
        ));
    }
    if info.bustype != BUS_USB || info.vendor as u16 != 0x0b05 || info.product as u16 != 0x19b6 {
        return Err(RogError::NotSupported(
            "the opened hidraw device identity does not match ASUS 0b05:19b6".to_string(),
        ));
    }
    if !(1..=4096).contains(&descriptor_size) {
        return Err(RogError::NotSupported(format!(
            "the opened hidraw descriptor size {descriptor_size} is invalid"
        )));
    }
    let mut descriptor = HidrawReportDescriptor {
        size: descriptor_size as u32,
        ..HidrawReportDescriptor::default()
    };
    // SAFETY: HIDIOCGRDESC fills at most descriptor.size bytes of the 4096-byte
    // inline buffer while the source file descriptor remains open.
    let descriptor_result = unsafe { libc::ioctl(fd, HIDIOCGRDESC, &mut descriptor) };
    if descriptor_result < 0 || descriptor.size as usize > descriptor.value.len() {
        return Err(RogError::NotSupported(
            "the opened Aura hidraw report descriptor could not be verified".to_string(),
        ));
    }
    let bytes = &descriptor.value[..descriptor.size as usize];
    let hash = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if hash != G615JM_REPORT_DESCRIPTOR_SHA256 {
        return Err(RogError::NotSupported(
            "the opened Aura hidraw descriptor hash is not allow-listed".to_string(),
        ));
    }
    let identity = AuraHidIdentity {
        vendor_id: info.vendor as u16,
        product_id: info.product as u16,
        interface_number: G615JM_AURA_USB_INTERFACE,
        driver: driver.map(str::to_string),
        board_name: board_name.to_string(),
        report_descriptor_sha256: hash,
        output_report_payload_bytes: parse_output_report_sizes(bytes).map_err(|error| {
            RogError::NotSupported(format!("invalid Aura HID report descriptor: {error}"))
        })?,
    };
    let matched = match_g615jm(&identity);
    if !matched.is_supported() {
        return Err(RogError::NotSupported(format!(
            "the opened Aura HID interface no longer matches: {}",
            matched.rejection_reasons.join("; ")
        )));
    }
    Ok(())
}

fn write_aura_report(
    file: &File,
    report: &[u8; AURA_OUTPUT_REPORT_BYTES],
    operation_started: Instant,
) -> rog_core::RogResult<()> {
    let operation_remaining = AURA_OPERATION_TIMEOUT
        .checked_sub(operation_started.elapsed())
        .ok_or_else(|| {
            RogError::TemporarilyUnavailable("Aura HID operation timed out".to_string())
        })?;
    let timeout = operation_remaining.min(AURA_REPORT_TIMEOUT);
    let timeout_ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    let mut pollfd = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: pollfd references one initialized descriptor for the duration of
    // the call; the owned File keeps that descriptor alive.
    let poll_result = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
    if poll_result <= 0 || pollfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return Err(RogError::TemporarilyUnavailable(
            "Aura HID device did not become writable before the deadline".to_string(),
        ));
    }
    // SAFETY: report is an initialized 64-byte buffer and the File owns a
    // writable hidraw descriptor. A single write is intentionally not retried.
    let written = unsafe {
        libc::write(
            file.as_raw_fd(),
            report.as_ptr().cast::<libc::c_void>(),
            report.len(),
        )
    };
    if written != report.len() as isize {
        return Err(RogError::TransientFailure(format!(
            "Aura HID report write returned {written}, expected {}",
            report.len()
        )));
    }
    Ok(())
}

fn map_lighting_error(error: RogError) -> fdo::Error {
    let privileged = match error {
        RogError::NotSupported(_) => PrivilegedError::new(
            PrivilegedErrorCode::NotSupported,
            "no approved ASUS lighting endpoint is available",
        ),
        RogError::InvalidInput(message) => {
            PrivilegedError::new(PrivilegedErrorCode::InvalidInput, message)
        }
        RogError::PermissionDenied(_) => PrivilegedError::new(
            PrivilegedErrorCode::PermissionDenied,
            "the approved ASUS lighting endpoint could not be written",
        ),
        RogError::TemporarilyUnavailable(_) => PrivilegedError::new(
            PrivilegedErrorCode::HardwareUnavailable,
            "the ASUS lighting hardware is temporarily unavailable",
        ),
        RogError::DependencyMissing(_) | RogError::TransientFailure(_) => PrivilegedError::new(
            PrivilegedErrorCode::BackendFailure,
            "the privileged ASUS lighting backend is unavailable",
        ),
        RogError::Unexpected(_) => PrivilegedError::new(
            PrivilegedErrorCode::Unexpected,
            "the ASUS lighting operation failed safely",
        ),
    };
    map_privileged_error(privileged)
}

fn map_battery_error(error: RogError) -> fdo::Error {
    let privileged = match error {
        RogError::NotSupported(_) => PrivilegedError::new(
            PrivilegedErrorCode::NotSupported,
            "no unambiguous standard battery charge-limit endpoint is available",
        ),
        RogError::InvalidInput(message) => {
            PrivilegedError::new(PrivilegedErrorCode::InvalidInput, message)
        }
        RogError::PermissionDenied(_) => PrivilegedError::new(
            PrivilegedErrorCode::PermissionDenied,
            "the validated battery charge-limit endpoint could not be written",
        ),
        RogError::TemporarilyUnavailable(_) => PrivilegedError::new(
            PrivilegedErrorCode::HardwareUnavailable,
            "the battery charge-limit endpoint is temporarily unavailable",
        ),
        RogError::DependencyMissing(_) | RogError::TransientFailure(_) => PrivilegedError::new(
            PrivilegedErrorCode::BackendFailure,
            "the privileged battery charge-limit backend failed",
        ),
        RogError::Unexpected(_) => PrivilegedError::new(
            PrivilegedErrorCode::Unexpected,
            "the battery charge-limit write or readback failed",
        ),
    };
    map_privileged_error(privileged)
}

fn map_privileged_error(error: PrivilegedError) -> fdo::Error {
    let message = format!("{}: {}", error.code.as_str(), error.message);
    match error.code {
        PrivilegedErrorCode::NotAuthorized | PrivilegedErrorCode::PermissionDenied => {
            fdo::Error::AccessDenied(message)
        }
        PrivilegedErrorCode::NotSupported => fdo::Error::NotSupported(message),
        PrivilegedErrorCode::InvalidInput => fdo::Error::InvalidArgs(message),
        _ => fdo::Error::Failed(message),
    }
}

async fn check_polkit_authorization(
    connection: &Connection,
    caller: &str,
    action: &str,
    allow_user_interaction: bool,
) -> fdo::Result<bool> {
    validate_polkit_action(action).map_err(|error| {
        fdo::Error::InvalidArgs(format!("{}: {}", error.code.as_str(), error.message))
    })?;

    let proxy = Proxy::new(connection, POLKIT_NAME, POLKIT_PATH, POLKIT_INTERFACE)
        .await
        .map_err(|_| fdo::Error::Failed("backend_failure: PolicyKit is unavailable".to_string()))?;
    let mut subject_details = HashMap::<String, OwnedValue>::new();
    subject_details.insert("name".to_string(), owned_value(caller.to_string()));
    let subject = ("system-bus-name", subject_details);
    let details = HashMap::<String, String>::new();
    let flags = if allow_user_interaction { 1_u32 } else { 0_u32 };
    let result: (bool, bool, HashMap<String, String>) = proxy
        .call("CheckAuthorization", &(subject, action, details, flags, ""))
        .await
        .map_err(|error| {
            let message = error.to_string().to_ascii_lowercase();
            if message.contains("cancel") {
                fdo::Error::AccessDenied("not_authorized: Authentication was cancelled".to_string())
            } else if message.contains("notauthorized") || message.contains("not authorized") {
                fdo::Error::AccessDenied(
                    "not_authorized: Administrator authorization was denied".to_string(),
                )
            } else {
                fdo::Error::Failed(
                    "backend_failure: PolicyKit authorization check failed".to_string(),
                )
            }
        })?;
    Ok(result.0)
}

fn owned_value<T>(value: T) -> OwnedValue
where
    T: Into<Value<'static>>,
{
    OwnedValue::try_from(value.into()).expect("OwnedValue conversion should succeed")
}

fn systemd_notify_address(socket: &OsStr) -> std::io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    use std::os::unix::ffi::OsStrExt;

    let path = socket.as_bytes();
    let abstract_socket = path.first() == Some(&b'@');
    if path.is_empty() || path.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid systemd notification socket path",
        ));
    }
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let path_offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
    let path_capacity = address.sun_path.len();
    let bytes = if abstract_socket { &path[1..] } else { path };
    let path_length = bytes.len() + usize::from(!abstract_socket);
    if bytes.is_empty() || path_length > path_capacity {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "systemd notification socket path is too long",
        ));
    }
    if abstract_socket {
        for (index, byte) in bytes.iter().enumerate() {
            address.sun_path[index + 1] = *byte as libc::c_char;
        }
    } else {
        for (index, byte) in bytes.iter().enumerate() {
            address.sun_path[index] = *byte as libc::c_char;
        }
    }
    Ok((address, (path_offset + path_length) as libc::socklen_t))
}

fn send_systemd_notification(socket_path: &OsStr, payload: &str) -> std::io::Result<()> {
    use std::os::fd::FromRawFd;

    if payload.is_empty() || payload.as_bytes().contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid systemd notification payload",
        ));
    }
    let (address, address_length) = systemd_notify_address(socket_path)?;
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let socket = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    let sent = unsafe {
        libc::sendto(
            std::os::fd::AsRawFd::as_raw_fd(&socket),
            payload.as_ptr().cast(),
            payload.len(),
            libc::MSG_NOSIGNAL,
            (&address as *const libc::sockaddr_un).cast(),
            address_length,
        )
    };
    if sent < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if sent as usize != payload.len() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WriteZero,
            "short systemd notification write",
        ));
    }
    Ok(())
}

fn configured_watchdog_socket(
    watchdog_usec: Option<&OsStr>,
    notify_socket: Option<&OsStr>,
) -> std::io::Result<Option<std::ffi::OsString>> {
    let Some(watchdog_usec) = watchdog_usec else {
        return Ok(None);
    };
    if watchdog_usec
        .to_str()
        .and_then(|value| value.parse::<u64>().ok())
        .is_none_or(|value| value == 0)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid systemd watchdog interval",
        ));
    }
    let socket = notify_socket.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "systemd watchdog is configured without NOTIFY_SOCKET",
        )
    })?;
    systemd_notify_address(socket)?;
    Ok(Some(socket.to_os_string()))
}

fn guardian_poll_interval(period: Duration) -> tokio::time::Interval {
    let mut tick = interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        // The root service intentionally ignores process-environment logging
        // overrides. Its packaged execution policy is fixed by systemd.
        .with_env_filter("info,rog_helper=debug")
        .with_target(false)
        .init();

    let service = PrivilegedService::new();
    let watchdog_socket = configured_watchdog_socket(
        std::env::var_os("WATCHDOG_USEC").as_deref(),
        std::env::var_os("NOTIFY_SOCKET").as_deref(),
    )
    .context("configure systemd watchdog")?;
    if let Err(error) = service.restore_fans_if_armed() {
        // Keep the marker and bring the service online so recovery can be
        // retried if the hwmon backend was only temporarily absent.
        warn!("could not restore fan Auto state left by an interrupted helper: {error}");
        service.set_last_recovery_result("failed_marker_retained");
        service
            .guardian_recovery_attempts
            .store(1, Ordering::Relaxed);
        if let Ok(mut safety) = service.cooling_safety.lock() {
            safety.recovery_result(false);
        }
    }
    let idle_service = service.clone();
    let connection = connection::Builder::system()
        .context("connect to the system D-Bus")?
        .name(PRIVILEGED_DBUS_NAME)
        .context("claim privileged D-Bus name")?
        .serve_at(PRIVILEGED_DBUS_PATH, service)
        .context("export privileged D-Bus object")?
        .build()
        .await
        .context("start privileged D-Bus service")?;

    info!(
        "privileged D-Bus service online: {PRIVILEGED_DBUS_NAME} {PRIVILEGED_DBUS_PATH} ({PRIVILEGED_DBUS_INTERFACE})"
    );
    let sleep_service = idle_service.clone();
    tokio::spawn(async move {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.login1")
            .expect("static logind sender is valid")
            .interface("org.freedesktop.login1.Manager")
            .expect("static logind interface is valid")
            .member("PrepareForSleep")
            .expect("static logind member is valid")
            .path("/org/freedesktop/login1")
            .expect("static logind path is valid")
            .build();
        loop {
            match Connection::system().await {
                Ok(system) => {
                    match zbus::MessageStream::for_match_rule(rule.clone(), &system, Some(8)).await
                    {
                        Ok(mut stream) => {
                            while let Some(message) = stream.next().await {
                                let Ok(message) = message else {
                                    break;
                                };
                                let Ok(preparing) = message.body().deserialize::<bool>() else {
                                    continue;
                                };
                                if preparing {
                                    match sleep_service.restore_fans_if_armed() {
                                        Ok(()) => {
                                            if let Ok(mut safety) =
                                                sleep_service.cooling_safety.lock()
                                            {
                                                safety.recovery_result(true);
                                            }
                                        }
                                        Err(error) => {
                                            sleep_service
                                                .set_last_recovery_result("failed_marker_retained");
                                            warn!("fan Auto recovery before suspend failed; marker retained: {error}");
                                            if let Ok(mut safety) =
                                                sleep_service.cooling_safety.lock()
                                            {
                                                safety.recovery_result(false);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(error) => warn!("fan suspend recovery subscription failed: {error}"),
                    }
                }
                Err(error) => warn!("system D-Bus unavailable for fan suspend recovery: {error}"),
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    let mut guardian_tick = guardian_poll_interval(Duration::from_secs(1));
    let mut idle_check = interval(Duration::from_secs(15));
    let mut watchdog_warning_reported = false;
    loop {
        tokio::select! {
            _ = guardian_tick.tick() => {
                idle_service.run_fan_guardian();
                if let Some(socket) = watchdog_socket.as_deref() {
                    match send_systemd_notification(socket, "WATCHDOG=1") {
                        Ok(()) => watchdog_warning_reported = false,
                        Err(error) if !watchdog_warning_reported => {
                            warn!("systemd watchdog notification failed; service will be restarted if the guardian does not recover: {error}");
                            watchdog_warning_reported = true;
                        }
                        Err(_) => {}
                    }
                }
            }
            signal = shutdown_signal() => {
                signal.context("listen for shutdown signal")?;
                break;
            }
            _ = idle_check.tick() => {
                if idle_service.idle_for() >= IDLE_TIMEOUT {
                    match idle_service.fan_safety_marker_exists() {
                        Ok(true) => {
                            // Stay resident while this helper owns an active
                            // curve so a clean stop can always restore Auto.
                            idle_service.touch();
                            continue;
                        }
                        Ok(false) => {}
                        Err(error) => {
                            warn!("could not verify the fan recovery marker; keeping helper online: {error}");
                            idle_service.touch();
                            continue;
                        }
                    }
                    info!("privileged helper idle timeout reached; exiting");
                    break;
                }
            }
        }
    }
    if let Err(error) = idle_service.shutdown_fans() {
        warn!("could not restore fans before privileged helper shutdown; recovery marker retained: {error}");
    }
    drop(connection);
    Ok(())
}

async fn shutdown_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rog_core::{
        require_authorized, PrivilegedErrorCode, POLKIT_ACTION_BATTERY_CONTROL,
        POLKIT_ACTION_CPU_CONTROL, POLKIT_ACTION_LIGHTING_CONTROL,
    };
    use rog_providers::hwmon::ASUS_WMI_CURVE_POINTS;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[cfg(unix)]
    fn privileged_fan_fixture(name: &str) -> (PathBuf, PathBuf) {
        let directory = std::env::temp_dir().join(format!(
            "rog-helper-privileged-fan-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let rpm = directory.join("hwmon/hwmon0");
        let curve = directory.join("hwmon/hwmon1");
        let device = directory.join("hwmon/asus-nb-wmi");
        fs::create_dir_all(&rpm).unwrap();
        fs::create_dir_all(&curve).unwrap();
        fs::create_dir_all(&device).unwrap();
        symlink(&device, rpm.join("device")).unwrap();
        symlink(&device, curve.join("device")).unwrap();
        fs::write(rpm.join("name"), "asus\n").unwrap();
        fs::write(rpm.join("fan1_input"), "2400\n").unwrap();
        fs::write(rpm.join("fan1_label"), "cpu_fan\n").unwrap();
        fs::write(curve.join("name"), "asus_custom_fan_curve\n").unwrap();
        fs::write(curve.join("pwm1_enable"), "1\n").unwrap();
        for point in 1..=ASUS_WMI_CURVE_POINTS {
            fs::write(
                curve.join(format!("pwm1_auto_point{point}_temp")),
                format!("{}\n", 30 + point * 5),
            )
            .unwrap();
            fs::write(
                curve.join(format!("pwm1_auto_point{point}_pwm")),
                format!("{}\n", 20 + point * 10),
            )
            .unwrap();
        }
        (directory, curve)
    }

    #[cfg(unix)]
    #[test]
    fn privileged_policy_rejection_does_not_write_or_recover_other_channels() {
        let (directory, curve_path) = privileged_fan_fixture("active-rejection");
        let mut service = PrivilegedService::new();
        service.fans = HwmonTelemetryProvider::new(directory.join("hwmon"));
        service.fan_safety_marker = directory.join("fan-control-active");
        write_fan_safety_marker(&service.fan_safety_marker, "asus-wmi:gpu").unwrap();
        let before = fs::read_dir(&curve_path)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| (entry.path(), fs::read(entry.path()).unwrap()))
            .collect::<Vec<_>>();
        let curve = FanCurve {
            domain: FanDomain::Cpu,
            points: vec![
                (35, 20),
                (45, 30),
                (55, 40),
                (65, 50),
                (75, 60),
                (85, 70),
                (90, 90),
                (95, 100),
            ]
            .into_iter()
            .map(|(temp_c, duty_percent)| FanPoint {
                temp_c,
                duty_percent,
            })
            .collect(),
        };
        let error = service
            .apply_fan_curve_locked("asus-wmi:cpu", curve)
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("custom fan-curve Apply is blocked"));
        for (path, contents) in before {
            assert_eq!(fs::read(path).unwrap(), contents);
        }
        assert_eq!(
            read_fan_safety_marker(&service.fan_safety_marker).unwrap(),
            vec!["asus-wmi:gpu"]
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn fan_transactions_share_a_lock_and_preserve_all_armed_channels() {
        let directory = std::env::temp_dir().join(format!(
            "rog-helper-fan-transaction-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let mut service = PrivilegedService::new();
        service.fan_safety_marker = directory.join("fan-control-active");
        // No hardware endpoints exist in this fixture.
        service.fans = HwmonTelemetryProvider::new(directory.join("hwmon"));
        let other = service.clone();
        let transaction = service.lock_fan_transaction().unwrap();
        assert!(matches!(
            other.fan_transaction.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        service.mark_fan_control_active("asus-wmi:cpu").unwrap();
        drop(transaction);
        let worker = std::thread::spawn(move || {
            let _transaction = other.lock_fan_transaction().unwrap();
            other.mark_fan_control_active("asus-wmi:gpu").unwrap();
        });
        worker.join().unwrap();
        assert_eq!(
            read_fan_safety_marker(&service.fan_safety_marker).unwrap(),
            vec!["asus-wmi:cpu", "asus-wmi:gpu"]
        );
        // Recovery cannot verify these absent channels and must keep the marker.
        assert!(service.restore_fans_if_armed().is_err());
        assert!(service.fan_safety_marker.exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pending_authorized_fan_mutation_is_rejected_after_shutdown() {
        let directory = std::env::temp_dir().join(format!(
            "rog-helper-fan-shutdown-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let mut service = PrivilegedService::new();
        service.fan_safety_marker = directory.join("fan-control-active");
        service.fans = HwmonTelemetryProvider::new(directory.join("hwmon"));
        // This clone represents a DBus call awaiting authorization. Its next
        // step after authorization must acquire the mutation guard.
        let pending_call = service.clone();
        assert!(pending_call.lock_fan_mutation().is_ok());
        service.shutdown_fans().unwrap();
        assert!(pending_call
            .lock_fan_mutation()
            .unwrap_err()
            .to_string()
            .contains("shutting down"));
        assert!(!service.fan_safety_marker.exists());
        // Auto-only recovery remains possible during shutdown.
        service.restore_fans_if_armed().unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn fan_recovery_fails_closed_when_transaction_lock_is_poisoned() {
        let service = PrivilegedService::new();
        let other = service.clone();
        let worker = std::thread::spawn(move || {
            let _transaction = other.lock_fan_transaction().unwrap();
            panic!("fixture poisons transaction lock");
        });
        assert!(worker.join().is_err());
        assert!(service
            .restore_fans_if_armed()
            .unwrap_err()
            .to_string()
            .contains("fan transaction lock is unavailable"));
    }

    #[test]
    fn helper_advertises_only_implemented_write_categories() {
        let (_, categories) = PrivilegedCapabilities::implemented_controls().encode();
        assert_eq!(categories, vec!["cpu", "battery", "fans", "lighting"]);
    }

    #[test]
    fn watchdog_notification_reaches_configured_systemd_socket() {
        let socket_path = std::env::temp_dir().join(format!(
            "rog-helper-watchdog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let receiver = std::os::unix::net::UnixDatagram::bind(&socket_path).unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        send_systemd_notification(socket_path.as_os_str(), "WATCHDOG=1").unwrap();
        let mut payload = [0; 32];
        let count = receiver.recv(&mut payload).unwrap();
        assert_eq!(&payload[..count], b"WATCHDOG=1");
        drop(receiver);
        fs::remove_file(socket_path).unwrap();
    }

    #[test]
    fn watchdog_socket_requires_a_valid_systemd_watchdog_configuration() {
        use std::ffi::OsStr;

        assert!(configured_watchdog_socket(None, None).unwrap().is_none());
        assert!(
            configured_watchdog_socket(Some(OsStr::new("0")), Some(OsStr::new("/tmp/x"))).is_err()
        );
        assert!(configured_watchdog_socket(Some(OsStr::new("15000000")), None).is_err());
        assert!(
            configured_watchdog_socket(Some(OsStr::new("15000000")), Some(OsStr::new(""))).is_err()
        );
        assert_eq!(
            configured_watchdog_socket(
                Some(OsStr::new("15000000")),
                Some(OsStr::new("/tmp/notify"))
            )
            .unwrap(),
            Some(std::ffi::OsString::from("/tmp/notify"))
        );
    }

    #[test]
    fn systemd_notify_address_handles_abstract_sockets_and_rejects_invalid_paths() {
        let (abstract_address, abstract_length) =
            systemd_notify_address(std::ffi::OsStr::new("@rog-helper-test")).unwrap();
        assert_eq!(abstract_address.sun_path[0], 0);
        assert!(abstract_length as usize > std::mem::offset_of!(libc::sockaddr_un, sun_path));
        assert!(systemd_notify_address(std::ffi::OsStr::new("@")).is_err());
        assert!(systemd_notify_address(std::ffi::OsStr::new("/tmp/\0bad")).is_err());
        assert!(
            systemd_notify_address(std::ffi::OsStr::new(&format!("/{}", "x".repeat(150)))).is_err()
        );
    }

    #[tokio::test]
    async fn delayed_guardian_interval_does_not_bunch_missed_recovery_ticks() {
        let mut tick = guardian_poll_interval(Duration::from_millis(20));
        tick.tick().await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        tick.tick().await;
        let resumed_at = Instant::now();
        tick.tick().await;
        assert!(resumed_at.elapsed() >= Duration::from_millis(15));
    }

    #[test]
    fn guardian_status_is_a_non_authorizing_read_only_diagnostic() {
        let mut service = PrivilegedService::new();
        service.fan_safety_marker = std::env::temp_dir().join(format!(
            "rog-helper-no-marker-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let (available, state, armed, attempts, last_result) = service.get_fan_guardian_status();
        assert!(available);
        assert_eq!(state, "unarmed");
        assert!(!armed);
        assert_eq!(attempts, 0);
        assert_eq!(last_result, "not_run");
    }

    #[test]
    fn authorization_failure_maps_to_not_authorized() {
        assert_eq!(
            require_authorized(false).unwrap_err().code,
            PrivilegedErrorCode::NotAuthorized
        );
    }

    #[test]
    fn intended_probe_actions_are_allow_listed() {
        assert!(validate_polkit_action(POLKIT_ACTION_CPU_CONTROL).is_ok());
        assert!(validate_polkit_action(POLKIT_ACTION_BATTERY_CONTROL).is_ok());
        assert!(validate_polkit_action(POLKIT_ACTION_FANS_CONTROL).is_ok());
        assert!(validate_polkit_action(POLKIT_ACTION_FANS_RECOVER).is_ok());
        assert!(validate_polkit_action(POLKIT_ACTION_LIGHTING_CONTROL).is_ok());
        assert!(validate_polkit_action("io.github.roghelper.system.configure").is_err());
    }

    #[test]
    fn native_aura_request_accepts_only_high_level_verified_fields() {
        let request = parse_native_aura_request("breathe", "#FF0000", "#0000FF", "medium", "")
            .expect("verified request");
        assert_eq!(request.mode, LightingMode::Breathe);
        assert_eq!(request.primary_rgb, Some(RgbColor::new(255, 0, 0)));
        assert_eq!(request.secondary_rgb, Some(RgbColor::new(0, 0, 255)));

        assert!(parse_native_aura_request("strobe", "#FF0000", "", "", "").is_err());
        assert!(parse_native_aura_request("static", "FF0000", "", "", "").is_err());
        assert!(parse_native_aura_request("static", "#FF0000", "", "fast", "").is_err());
        assert!(parse_native_aura_request("rainbow-cycle", "", "#0000FF", "medium", "").is_err());
        assert!(parse_native_aura_request("rainbow-wave", "", "", "medium", "clockwise").is_err());
    }

    #[test]
    fn unvalidated_native_aura_rejects_before_any_privileged_side_effect() {
        let mut side_effects = [0; 5]; // authorization, HID open, ioctl, report, write
        let result = native_aura_write_policy(NATIVE_AURA_RGB_WRITES_ENABLED);
        if result.is_ok() {
            for effect in &mut side_effects {
                *effect += 1;
            }
        }

        let error = result.expect_err("unvalidated native Aura writes must be rejected");
        assert_eq!(error.code, PrivilegedErrorCode::NotSupported);
        assert!(error.message.contains("physical_validation_required"));
        assert_eq!(side_effects, [0; 5]);
    }

    #[test]
    fn native_aura_request_rejects_malformed_and_injection_shaped_fields() {
        for mode in [
            "Static",
            "static\0",
            "/dev/rog-helper-aura",
            "/dev/hidraw0",
            "5d b3 00 00 ff 00 00",
        ] {
            assert!(
                parse_native_aura_request(mode, "#FF0000", "", "", "").is_err(),
                "mode {mode:?} must not cross the high-level Aura boundary"
            );
        }

        for colour in [
            "FF0000",
            "#FFF",
            "#FF000000",
            "#GG0000",
            " #FF0000",
            "#FF0000\0",
            "/dev/hidraw0",
        ] {
            assert!(
                parse_native_aura_request("static", colour, "", "", "").is_err(),
                "colour {colour:?} must use exact #RRGGBB form"
            );
            assert!(
                parse_native_aura_request("breathe", "#FF0000", colour, "medium", "").is_err(),
                "secondary colour {colour:?} must use exact #RRGGBB form"
            );
        }

        for speed in ["Fast", "turbo", "fast\0", "/dev/hidraw0", "0xf5"] {
            assert!(
                parse_native_aura_request("pulse", "#FF0000", "", speed, "").is_err(),
                "speed {speed:?} must not reach packet encoding"
            );
        }

        for direction in ["Right", "clockwise", "left\0", "/dev/hidraw0", "0x01"] {
            assert!(
                parse_native_aura_request("rainbow-wave", "", "", "medium", direction).is_err(),
                "direction {direction:?} must not reach packet encoding"
            );
        }
    }

    #[test]
    fn native_aura_requires_exactly_one_supported_target() {
        assert!(validate_supported_aura_count(0).is_err());
        assert!(validate_supported_aura_count(1).is_ok());
        assert!(validate_supported_aura_count(2).is_err());
    }

    #[test]
    fn native_aura_duplicate_and_rate_limit_decisions_are_deterministic() {
        let request = parse_native_aura_request("static", "#FFFFFF", "", "", "")
            .expect("valid static request");
        let other = parse_native_aura_request("static", "#FF0000", "", "", "")
            .expect("valid static request");
        let start = Instant::now();
        let mut state = NativeAuraControlState {
            last_request: Some(request.clone()),
            last_device_generation: Some((1, 2)),
            last_attempt: Some(start),
        };

        assert_eq!(
            state.decide(&request, (1, 2), start + Duration::from_millis(1)),
            AuraWriteDecision::Duplicate
        );
        assert_eq!(
            state.decide(&request, (3, 4), start + Duration::from_millis(1)),
            AuraWriteDecision::RateLimited
        );
        assert_eq!(
            state.decide(&other, (1, 2), start + Duration::from_millis(249)),
            AuraWriteDecision::RateLimited
        );
        assert_eq!(
            state.decide(&other, (1, 2), start + Duration::from_millis(250)),
            AuraWriteDecision::Proceed
        );

        state.last_attempt = None;
        assert_eq!(
            state.decide(&request, (9, 9), start),
            AuraWriteDecision::Proceed
        );
    }

    #[cfg(unix)]
    #[test]
    fn fan_safety_marker_rejects_a_symlink() {
        use std::os::unix::fs::symlink;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rog-helper-marker-test-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("fixture root");
        let outside = root.join("outside");
        fs::write(&outside, "unchanged\n").expect("outside file");
        let marker = root.join("fan-control-active");
        symlink(&outside, &marker).expect("marker symlink");

        assert!(write_fan_safety_marker(&marker, "asus-wmi:cpu").is_err());
        assert_eq!(
            fs::read_to_string(&outside).expect("outside read"),
            "unchanged\n"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fan_safety_marker_tracks_exact_semantic_channels() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rog-helper-marker-channels-test-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let marker = root.join("fan-control-active");

        write_fan_safety_marker(&marker, "asus-wmi:gpu").unwrap();
        write_fan_safety_marker(&marker, "asus-wmi:cpu").unwrap();
        write_fan_safety_marker(&marker, "asus-wmi:gpu").unwrap();

        assert_eq!(
            read_fan_safety_marker(&marker).unwrap(),
            vec!["asus-wmi:cpu".to_string(), "asus-wmi:gpu".to_string()]
        );
        assert!(write_fan_safety_marker(&marker, "hwmon0:fan1").is_err());
        assert_eq!(
            read_fan_safety_marker(&marker).unwrap(),
            vec!["asus-wmi:cpu".to_string(), "asus-wmi:gpu".to_string()]
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn active_session_recovery_rejects_legacy_global_marker() {
        assert!(validate_active_session_fan_recovery_scope(&[
            LEGACY_FAN_SAFETY_MARKER_ENTRY.to_string()
        ])
        .is_err());
        assert!(validate_active_session_fan_recovery_scope(&[
            "asus-wmi:cpu".to_string(),
            "asus-wmi:gpu".to_string(),
        ])
        .is_ok());
    }

    #[test]
    fn armed_channel_validation_rejects_a_missing_channel() {
        let available = vec![FanInfo {
            id: "asus-wmi:cpu".to_string(),
            index: 1,
            label: "CPU Fan".to_string(),
            mapping_confidence: rog_core::FanMappingConfidence::HardwareLabel,
            current_rpm: Some(2_000),
            telemetry_source: "fixture".to_string(),
            sampled_at_ms: 1,
            freshness: "fresh".to_string(),
            telemetry_reason: "fresh_numeric".to_string(),
            min_rpm: None,
            max_rpm: None,
            current_percent: None,
            rpm_readable: true,
            pwm_endpoint_verified: true,
            direct_write: false,
            privileged_write: true,
            authorization: "authorized".to_string(),
            access_state: "writable_via_helper".to_string(),
            controllable: true,
            supports_manual_percent: false,
            supports_manual_rpm_target: false,
            supports_curve: true,
            supports_auto: true,
            fan_write_policy: rog_core::FanWritePolicyDecision::default(),
            curve_readback: None,
            rollback_available: true,
            backend: "asus-wmi-curve".to_string(),
            endpoints: Vec::new(),
            notes: Vec::new(),
            warnings: Vec::new(),
        }];

        assert!(validate_armed_fans_available(&["asus-wmi:cpu".to_string()], &available).is_ok());
        let error = validate_armed_fans_available(
            &["asus-wmi:cpu".to_string(), "asus-wmi:gpu".to_string()],
            &available,
        )
        .expect_err("missing armed GPU must retain recovery state");
        assert!(matches!(error, RogError::TemporarilyUnavailable(_)));
    }

    #[test]
    fn marker_recovery_attempts_all_channels_and_retains_unproven_state() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rog-helper-marker-recovery-test-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("fixture root");
        let marker = root.join("fan-control-active");
        write_fan_safety_marker(&marker, "asus-wmi:cpu").unwrap();
        write_fan_safety_marker(&marker, "asus-wmi:gpu").unwrap();
        let available = [
            test_verified_fan("asus-wmi:cpu"),
            test_verified_fan("asus-wmi:gpu"),
        ];

        let mut attempted = Vec::new();
        let error = restore_fan_safety_marker(&marker, &available, |fan_id| {
            let fan_id = fan_id.expect("exact marker recovery uses semantic IDs");
            attempted.push(fan_id.to_string());
            if fan_id == "asus-wmi:gpu" {
                Err(RogError::Unexpected("injected Auto failure".to_string()))
            } else {
                Ok(())
            }
        })
        .expect_err("failed recovery must keep its marker");
        assert!(matches!(error, RogError::Unexpected(_)));
        assert_eq!(attempted, vec!["asus-wmi:cpu", "asus-wmi:gpu"]);
        assert_eq!(
            read_fan_safety_marker(&marker).unwrap(),
            vec!["asus-wmi:cpu".to_string(), "asus-wmi:gpu".to_string()]
        );

        let missing = [test_verified_fan("asus-wmi:cpu")];
        let error = restore_fan_safety_marker(&marker, &missing, |_| {
            panic!("missing armed channels must be detected before writes")
        })
        .expect_err("missing GPU must retain recovery marker");
        assert!(matches!(error, RogError::TemporarilyUnavailable(_)));
        assert_eq!(read_fan_safety_marker(&marker).unwrap().len(), 2);

        restore_fan_safety_marker(&marker, &available, |_| Ok(())).unwrap();
        assert!(!marker.exists());
        let _ = fs::remove_dir_all(root);
    }

    fn test_verified_fan(id: &str) -> FanInfo {
        FanInfo {
            id: id.to_string(),
            index: 1,
            label: id.to_string(),
            mapping_confidence: rog_core::FanMappingConfidence::HardwareLabel,
            current_rpm: Some(2_000),
            telemetry_source: "fixture".to_string(),
            sampled_at_ms: 1,
            freshness: "fresh".to_string(),
            telemetry_reason: "fresh_numeric".to_string(),
            min_rpm: None,
            max_rpm: None,
            current_percent: None,
            rpm_readable: true,
            pwm_endpoint_verified: true,
            direct_write: false,
            privileged_write: true,
            authorization: "authorized".to_string(),
            access_state: "writable_via_helper".to_string(),
            controllable: true,
            supports_manual_percent: false,
            supports_manual_rpm_target: false,
            supports_curve: true,
            supports_auto: true,
            fan_write_policy: rog_core::FanWritePolicyDecision::default(),
            curve_readback: None,
            rollback_available: true,
            backend: "asus-wmi-curve".to_string(),
            endpoints: Vec::new(),
            notes: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn test_guardian_fan(id: &str) -> FanInfo {
        let mut fan = test_verified_fan(id);
        fan.curve_readback = Some(rog_core::FanCurveReadback {
            curve: FanCurve {
                domain: fan_domain(id).unwrap(),
                points: Vec::new(),
            },
            raw_pwm: Vec::new(),
            enable_mode: 1,
        });
        fan.fan_write_policy = rog_core::FanWritePolicyDecision {
            state: rog_core::FanWriteSupportState::VerifiedWrite,
            physical_validation_recorded: true,
            custom_curve_authorized: true,
            high_temperature_c: Some(80),
            terminal_temperature_c: Some(95),
            minimum_active_rpm: Some(500),
            sensor_minimum_temperature_c: Some(5),
            temperature_sensor_id: Some("coretemp:device0:temp1_input".to_string()),
            ..rog_core::FanWritePolicyDecision::default()
        };
        fan
    }

    #[test]
    fn recovery_requires_driver_reported_auto_state_for_every_recorded_channel() {
        let armed = vec!["asus-wmi:cpu".to_string(), "asus-wmi:gpu".to_string()];
        let mut cpu = test_verified_fan("asus-wmi:cpu");
        let mut gpu = test_verified_fan("asus-wmi:gpu");
        let readback = |enable_mode| rog_core::FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: Vec::new(),
            },
            raw_pwm: Vec::new(),
            enable_mode,
        };
        cpu.curve_readback = Some(readback(2));
        gpu.curve_readback = Some(readback(2));
        assert!(fan_auto_readback_confirmed(
            &armed,
            &[cpu.clone(), gpu.clone()]
        ));
        gpu.curve_readback = Some(readback(1));
        assert!(!fan_auto_readback_confirmed(&armed, &[cpu.clone(), gpu]));
        assert!(!fan_auto_readback_confirmed(&armed, &[cpu]));
        assert!(!fan_auto_readback_confirmed(&[], &[]));
    }

    #[test]
    fn guardian_uses_exact_sensor_and_recorded_rpm_floor_without_inventing_samples() {
        let fan = test_guardian_fan("asus-wmi:cpu");
        let armed = vec![fan.id.clone()];
        let sensor_id = "coretemp:device0:temp1_input".to_string();
        let readings = std::collections::BTreeMap::from([(sensor_id, 50.0)]);
        let mut zero_rpm_fan = fan.clone();
        zero_rpm_fan.current_rpm = Some(0);
        let observation = evaluate_fan_guardian_observation(
            &armed,
            Some(&[zero_rpm_fan.clone()]),
            Some(&readings),
            Some(Duration::from_millis(10)),
            true,
        );
        assert!(observation.temperatures_available);
        assert!(observation.fan_rpm_available);
        assert!(!observation.cooling_expected);
        assert!(!observation.fan_stall_detected);
        assert!(!observation.terminal_temperature_reached);
        let unknown_source_age = evaluate_fan_guardian_observation(
            &armed,
            Some(&[zero_rpm_fan.clone()]),
            Some(&readings),
            Some(Duration::from_millis(10)),
            false,
        );
        assert!(unknown_source_age.temperatures_available);
        assert!(!unknown_source_age.source_age_verified);
        assert!(unknown_source_age.identity_verified);
        let mut age_machine = CoolingSafetyMachine::with_state(CoolingSafetyState::CustomActive);
        for _ in 0..2 {
            assert_eq!(age_machine.observe(unknown_source_age), CoolingAction::None);
        }
        assert_eq!(
            age_machine.observe(unknown_source_age),
            CoolingAction::RestoreFirmwareAuto
        );
        assert!(
            evaluate_fan_guardian_observation(
                &armed,
                Some(&[zero_rpm_fan.clone()]),
                Some(&readings),
                Some(Duration::from_millis(10)),
                true,
            )
            .temperatures_available
        );

        let invalid_sensor_readings =
            std::collections::BTreeMap::from([("coretemp:device0:temp1_input".to_string(), 0.0)]);
        let invalid_sensor = evaluate_fan_guardian_observation(
            &armed,
            Some(&[zero_rpm_fan.clone()]),
            Some(&invalid_sensor_readings),
            Some(Duration::from_millis(10)),
            true,
        );
        assert!(!invalid_sensor.temperatures_available);
        assert!(!invalid_sensor.identity_verified);

        let high_readings =
            std::collections::BTreeMap::from([("coretemp:device0:temp1_input".to_string(), 85.0)]);
        let observation = evaluate_fan_guardian_observation(
            &armed,
            Some(&[zero_rpm_fan.clone()]),
            Some(&high_readings),
            Some(Duration::from_millis(10)),
            true,
        );
        assert!(observation.cooling_expected);
        assert!(observation.fan_stall_detected);
        let mut machine = CoolingSafetyMachine::with_state(CoolingSafetyState::CustomActive);
        for _ in 0..2 {
            assert_eq!(machine.observe(observation), CoolingAction::None);
        }
        assert_eq!(
            machine.observe(observation),
            CoolingAction::RestoreFirmwareAuto
        );

        let terminal_readings =
            std::collections::BTreeMap::from([("coretemp:device0:temp1_input".to_string(), 95.0)]);
        let terminal = evaluate_fan_guardian_observation(
            &armed,
            Some(&[fan]),
            Some(&terminal_readings),
            Some(Duration::from_millis(10)),
            true,
        );
        assert!(terminal.terminal_temperature_reached);
        assert_eq!(
            CoolingSafetyMachine::default().observe(terminal),
            CoolingAction::RestoreFirmwareAuto
        );

        let missing = evaluate_fan_guardian_observation(
            &armed,
            Some(&[zero_rpm_fan]),
            None,
            Some(Duration::from_millis(10)),
            true,
        );
        assert!(!missing.temperatures_available);
        assert!(!missing.identity_verified);
    }
}
