use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use futures_util::StreamExt;
use regex::Regex;
use rog_core::{
    config_path, config_to_toml, cpu_request_readback_matches, dbus_keys, legacy_ui_config_path,
    load_or_migrate, native_aura_readiness_reason, save_config_atomic, validate_config, AppConfig,
    AppState, BatteryFreshnessBarrier, BatteryLimitPercent, BatteryState, ClockObservation,
    ComponentRetryState, CpuAccessState, CpuAuthorization, CpuCaps, CpuControlAccess,
    CpuControlRequest, CpuPathAccess, CpuPowerMode, CpuTelemetry, DependencyStatus, DeviceCaps,
    FanCaps, FanControlMode, FanCurve, FanDomain, FanInfo, FanMappingConfidence, FanPoint,
    FanState, FanTelemetry, FeatureAccessState, FeatureAvailability, FreshnessDecision,
    FreshnessEvent, FreshnessSample, GpuMode, GpuSwitchState, LightingApplyOutcome,
    LightingApplyRequest, LightingBackendKind, LightingCaps, LightingDiagnostics,
    LightingDirection, LightingMode, LightingSpeed, LightingState, NamedProfile,
    PerformanceProfile, PermissionStatus, PolicyAction, PolicyConfig, PolicyState, PowerSource,
    ProfileSettings, RgbColor, SetupIssue, SetupStatus, SuspendGapDetector, TelemetrySnapshot,
    ThermalDiagnosticEngine, ThermalHistory, ThermalHistoryMetric, PRIVILEGED_API_VERSION,
};
use rog_providers::asusd::AsusdPlatformProvider;
use rog_providers::aura::{
    AsusdAuraDirection, AsusdAuraSpeed, AsusdAuraZone, AuraProbeDiagnostics, AuraProvider,
};
use rog_providers::aura_hid::{
    g615jm_lighting_caps, scan_native_aura_hid, AuraHidScan, G615JM_PHYSICAL_VALIDATION_RECORDED,
};
use rog_providers::cpu::CpuTelemetryProvider;
use rog_providers::hwmon::HwmonTelemetryProvider;
use rog_providers::kbd_backlight::KbdBacklightSysfs;
use rog_providers::lighting::build_lighting_diagnostics;
use rog_providers::memory::MemoryTelemetryProvider;
use rog_providers::nvidia_smi::NvidiaSmiTelemetryProvider;
use rog_providers::power_supply::{BatteryChargeLimitControl, PowerSupplySysfsProvider};
use rog_providers::setup::{probe_setup_status, RogHelperdProbe};
use rog_providers::supergfx::{SupergfxCaps, SupergfxProvider, SupergfxSwitchStatus};
use rog_providers::traits::{BatteryProvider, GpuProvider, ProfileProvider};
use rog_providers::upower::{UPowerProvider, UPowerStatus};
use tokio::time::interval;
use tracing::{info, warn};
use zbus::fdo;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{connection, interface, message::Header, Connection};

mod privileged_client;
mod storage_dbus;
mod storage_execution;

fn choose_storage_health(
    cached: Option<rog_core::StorageHealth>,
    direct: Option<rog_core::StorageHealth>,
) -> Option<rog_core::StorageHealth> {
    direct
        .as_ref()
        .filter(|health| matches!(health.state.as_str(), "healthy" | "attention" | "critical"))
        .cloned()
        .or(cached)
        .or(direct)
}

#[cfg(test)]
mod storage_health_selection_tests {
    use super::*;

    #[test]
    fn unavailable_direct_result_is_preserved_without_cache() {
        let direct = rog_core::StorageHealth {
            state: "permission_denied".into(),
            ..Default::default()
        };
        assert_eq!(
            choose_storage_health(None, Some(direct)).unwrap().state,
            "permission_denied"
        );
    }
}

const DBUS_NAME: &str = "io.github.roghelper.Daemon";
const DBUS_PATH: &str = "/io/github/roghelper/Daemon";
const DBUS_IFACE: &str = "io.github.roghelper.Daemon1";
static PROFILE_ID_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const THERMAL_HISTORY_WIRE_SENSORS: usize = rog_core::MAX_TRANSMITTED_SENSORS;
const THERMAL_HISTORY_WIRE_POINTS: usize = 60;
const THERMAL_HISTORY_RANGES_SECONDS: &[u64] = &[60, 300, 900, 3_600];

#[derive(Debug)]
struct SharedState {
    inner: RwLock<AppState>,
    storage: RwLock<rog_core::StorageState>,
    control: RwLock<ControlState>,
    config: RwLock<AppConfig>,
    config_path: Option<PathBuf>,
    cpu_privilege: RwLock<CpuPrivilegeState>,
    fan_authorization: RwLock<String>,
    lighting_authorization: RwLock<String>,
    native_lighting: RwLock<NativeLightingState>,
    policy: RwLock<PolicyState>,
    power_freshness: Mutex<BatteryFreshnessBarrier>,
    automation_status: RwLock<AutomationRuntimeStatus>,
    automation_retry: Mutex<AutomationRetryRuntime>,
    automation_write_gate: Mutex<()>,
    hardware_control_lock: tokio::sync::Mutex<()>,
    storage_operation_lock: tokio::sync::Mutex<()>,
    storage_operation_uncertain: AtomicBool,
    automation_generation: AtomicU64,
}

// shortcut: keep writes disabled until transition and resume behavior are verified.
const POWER_SOURCE_AUTOMATION_ENABLED: bool = false;

fn initial_power_freshness_barrier() -> BatteryFreshnessBarrier {
    let mut barrier = BatteryFreshnessBarrier::default();
    barrier.invalidate(
        FreshnessEvent::DaemonStartup,
        now_epoch_secs().unwrap_or(u64::MAX),
    );
    barrier
}

fn usable_battery_source_sample(
    sample: Option<rog_providers::upower::BatterySourceSample>,
    telemetry_source: Option<PowerSource>,
    boottime_ms: Option<u64>,
) -> bool {
    let (Some(sample), Some(now)) = (sample, boottime_ms) else {
        return false;
    };
    Some(sample.source) == telemetry_source && sample.is_fresh_at(now)
}

fn battery_source_sample_status(
    sample: Option<rog_providers::upower::BatterySourceSample>,
    telemetry_source: Option<PowerSource>,
    boottime_ms: Option<u64>,
) -> &'static str {
    let Some(sample) = sample else {
        return "missing";
    };
    if Some(sample.source) != telemetry_source {
        return "source inconsistent";
    }
    let Some(now) = boottime_ms else {
        return "monotonic clock unavailable";
    };
    if sample.is_fresh_at(now) {
        "fresh"
    } else {
        "stale"
    }
}

#[derive(Debug, Clone)]
struct AutomationRuntimeStatus {
    state: &'static str,
    last_transition_ms: Option<u64>,
    last_profile_id: Option<String>,
    pending_profile_id: Option<String>,
    component_results: Vec<ComponentOutcome>,
    source_freshness: String,
    retry_status: String,
    explanation: String,
    last_result: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ComponentOutcome {
    component: &'static str,
    state: &'static str,
    detail: String,
}

#[derive(Debug, Default)]
struct AutomationRetryRuntime {
    target: Option<AutomationRetryTarget>,
    components: HashMap<&'static str, ComponentRetryState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AutomationRetryTarget {
    action: PolicyAction,
    profile_id: String,
    generation: u64,
}

fn retry_components_due(
    runtime: &mut AutomationRetryRuntime,
    profile: &NamedProfile,
    source: PowerSource,
    generation: u64,
    now_boottime_ms: u64,
) -> bool {
    let mut due = false;
    if let Some(desired) = &profile.settings.platform_profile {
        let key = format!("platform_profile:{desired:?}");
        due |= runtime
            .components
            .entry("platform_profile")
            .or_default()
            .ready_for(&key, source, generation, now_boottime_ms);
    }
    if let Some(desired) = profile.settings.battery_charge_limit {
        let key = format!("battery_charge_limit:{desired}");
        due |= runtime
            .components
            .entry("battery_charge_limit")
            .or_default()
            .ready_for(&key, source, generation, now_boottime_ms);
    }
    due
}

trait ApprovedAutomationBackend {
    async fn read_platform_profile(&self) -> Result<PerformanceProfile, String>;
    async fn prepare_platform_profile_write(
        &self,
        profile: PerformanceProfile,
    ) -> Result<PreparedAutomationWrite<'_>, String>;
    async fn read_battery_limit(&self) -> Result<BatteryLimitPercent, String>;
    async fn prepare_battery_limit_write(
        &self,
        limit: BatteryLimitPercent,
    ) -> Result<PreparedAutomationWrite<'_>, String>;
}

type PreparedAutomationWrite<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

async fn with_automation_write_gate<P>(
    write_gate: &Mutex<()>,
    mut preflight: P,
    prepared_write: PreparedAutomationWrite<'_>,
) -> Result<(), String>
where
    P: FnMut() -> Result<(), String>,
{
    let mut write = prepared_write;
    let mut started = false;
    std::future::poll_fn(|context| {
        if started {
            return write.as_mut().poll(context);
        }
        let _guard = match write_gate.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return std::task::Poll::Ready(Err(
                    "preflight: write-intent lock is poisoned".into()
                ))
            }
        };
        if let Err(error) = preflight() {
            return std::task::Poll::Ready(Err(format!("preflight: {error}")));
        }
        match write.as_mut().poll(context) {
            std::task::Poll::Pending => {
                started = true;
                std::task::Poll::Pending
            }
            ready => ready,
        }
    })
    .await
}

impl ApprovedAutomationBackend for RogHelperDaemon {
    async fn read_platform_profile(&self) -> Result<PerformanceProfile, String> {
        self.asusd
            .as_ref()
            .ok_or_else(|| "asusd platform-profile backend unavailable".to_string())?
            .get_profile()
            .await
            .map_err(|error| error.to_string())
    }

    async fn prepare_platform_profile_write(
        &self,
        profile: PerformanceProfile,
    ) -> Result<PreparedAutomationWrite<'_>, String> {
        let write = self
            .asusd
            .as_ref()
            .ok_or_else(|| "asusd platform-profile backend unavailable".to_string())?
            .prepare_profile_write(profile)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Box::pin(async move {
            write.await.map_err(|error| error.to_string())
        }))
    }

    async fn read_battery_limit(&self) -> Result<BatteryLimitPercent, String> {
        match self.read_state().caps.battery_limit_backend.as_str() {
            "asusd" => self
                .asusd
                .as_ref()
                .ok_or_else(|| "asusd battery-limit backend unavailable".to_string())?
                .get_limit()
                .await
                .map_err(|error| error.to_string()),
            "power_supply_sysfs" => self
                .battery_charge_limit
                .as_ref()
                .ok_or_else(|| "battery-limit backend unavailable".to_string())?
                .read_limit()
                .map_err(|error| error.to_string()),
            _ => Err("unapproved battery-limit backend".into()),
        }
    }

    async fn prepare_battery_limit_write(
        &self,
        limit: BatteryLimitPercent,
    ) -> Result<PreparedAutomationWrite<'_>, String> {
        match self.read_state().caps.battery_limit_backend.as_str() {
            "asusd" => {
                let write = self
                    .asusd
                    .as_ref()
                    .ok_or_else(|| "asusd battery-limit backend unavailable".to_string())?
                    .prepare_battery_limit_write(limit)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Box::pin(async move {
                    write.await.map_err(|error| error.to_string())
                }))
            }
            "power_supply_sysfs" => {
                let control = self
                    .battery_charge_limit
                    .as_ref()
                    .filter(|control| control.can_write_directly())
                    .ok_or_else(|| "noninteractive battery-limit write unavailable".to_string())?
                    .clone();
                Ok(Box::pin(async move {
                    control
                        .set_limit(limit)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }))
            }
            _ => Err("unapproved battery-limit backend".into()),
        }
    }
}

async fn apply_profile_component<B, F>(
    backend: &B,
    write_gate: &Mutex<()>,
    desired: PerformanceProfile,
    mut preflight: F,
) -> ComponentOutcome
where
    B: ApprovedAutomationBackend,
    F: FnMut() -> Result<(), String>,
{
    let component = "platform_profile";
    if let Err(detail) = preflight() {
        return ComponentOutcome {
            component,
            state: "blocked",
            detail,
        };
    }
    match backend.read_platform_profile().await {
        Ok(actual) if actual == desired => ComponentOutcome {
            component,
            state: "unchanged_confirmed",
            detail: "backend readback already matches".into(),
        },
        Err(detail) => ComponentOutcome {
            component,
            state: "failed",
            detail,
        },
        Ok(_) => {
            let prepared = match backend
                .prepare_platform_profile_write(desired.clone())
                .await
            {
                Ok(write) => write,
                Err(detail) => {
                    return ComponentOutcome {
                        component,
                        state: "failed",
                        detail,
                    }
                }
            };
            let write_result =
                with_automation_write_gate(write_gate, &mut preflight, prepared).await;
            if let Err(error) = &write_result {
                if let Some(detail) = error.strip_prefix("preflight: ") {
                    return ComponentOutcome {
                        component,
                        state: "blocked",
                        detail: detail.into(),
                    };
                }
            }
            match backend.read_platform_profile().await {
                Ok(actual) if actual == desired => ComponentOutcome {
                    component,
                    state: "confirmed",
                    detail: write_result.err().map_or_else(
                        || "backend readback matches".into(),
                        |error| format!("write response was {error}; backend readback matches"),
                    ),
                },
                Ok(actual) => ComponentOutcome {
                    component,
                    state: "failed",
                    detail: format!(
                        "backend readback {actual:?} does not match requested {desired:?}"
                    ),
                },
                Err(error) => ComponentOutcome {
                    component,
                    state: "failed",
                    detail: format!("backend readback failed: {error}"),
                },
            }
        }
    }
}

async fn apply_battery_limit_component<B, F>(
    backend: &B,
    write_gate: &Mutex<()>,
    desired: BatteryLimitPercent,
    mut preflight: F,
) -> ComponentOutcome
where
    B: ApprovedAutomationBackend,
    F: FnMut() -> Result<(), String>,
{
    let component = "battery_charge_limit";
    if let Err(detail) = preflight() {
        return ComponentOutcome {
            component,
            state: "blocked",
            detail,
        };
    }
    match backend.read_battery_limit().await {
        Ok(actual) if actual == desired => ComponentOutcome {
            component,
            state: "unchanged_confirmed",
            detail: "backend readback already matches".into(),
        },
        Err(detail) => ComponentOutcome {
            component,
            state: "failed",
            detail,
        },
        Ok(_) => {
            let prepared = match backend.prepare_battery_limit_write(desired).await {
                Ok(write) => write,
                Err(detail) => {
                    return ComponentOutcome {
                        component,
                        state: "failed",
                        detail,
                    }
                }
            };
            let write_result =
                with_automation_write_gate(write_gate, &mut preflight, prepared).await;
            if let Err(error) = &write_result {
                if let Some(detail) = error.strip_prefix("preflight: ") {
                    return ComponentOutcome {
                        component,
                        state: "blocked",
                        detail: detail.into(),
                    };
                }
            }
            match backend.read_battery_limit().await {
                Ok(actual) if actual == desired => ComponentOutcome {
                    component,
                    state: "confirmed",
                    detail: write_result.err().map_or_else(
                        || "backend readback matches".into(),
                        |error| format!("write response was {error}; backend readback matches"),
                    ),
                },
                Ok(actual) => ComponentOutcome {
                    component,
                    state: "failed",
                    detail: format!(
                        "backend readback {} does not match requested {}",
                        actual.0, desired.0
                    ),
                },
                Err(error) => ComponentOutcome {
                    component,
                    state: "failed",
                    detail: format!("backend readback failed: {error}"),
                },
            }
        }
    }
}

fn format_component_outcome(outcome: &ComponentOutcome) -> String {
    let name = match outcome.component {
        "platform_profile" => "platform profile",
        "battery_charge_limit" => "battery limit",
        _ => "automation component",
    };
    match outcome.state {
        "confirmed" => format!("{name} applied and read back: {}", outcome.detail),
        "unchanged_confirmed" => format!("{name} unchanged (readback matches): {}", outcome.detail),
        "blocked" => format!("blocked: {name}: {}", outcome.detail),
        "skipped" => format!("skipped: {name}: {}", outcome.detail),
        "pending" => format!("pending: {name}: {}", outcome.detail),
        _ => format!("failed: {name}: {}", outcome.detail),
    }
}

impl Default for AutomationRuntimeStatus {
    fn default() -> Self {
        Self {
            state: "disabled",
            last_transition_ms: None,
            last_profile_id: None,
            pending_profile_id: None,
            component_results: Vec::new(),
            source_freshness: "unknown".into(),
            retry_status: "not scheduled".into(),
            explanation: "Automation is disabled.".into(),
            last_result: "No automatic profile has been applied this session.".into(),
        }
    }
}

fn selected_automation_profile_id(
    preferences: &rog_core::AutomationPreferences,
    source: PowerSource,
) -> Option<&str> {
    match source {
        PowerSource::Ac => preferences.ac_profile_id.as_deref(),
        PowerSource::Battery => preferences.battery_profile_id.as_deref(),
    }
}

fn automation_rules_changed(previous: &AppConfig, current: &AppConfig) -> bool {
    let before = &previous.automation;
    let after = &current.automation;
    if (
        before.enabled,
        before.manual_override,
        &before.ac_profile_id,
        &before.battery_profile_id,
        &before.battery_recovery_profile_id,
        before.battery_threshold_percent,
        before.battery_return_threshold_percent,
    ) != (
        after.enabled,
        after.manual_override,
        &after.ac_profile_id,
        &after.battery_profile_id,
        &after.battery_recovery_profile_id,
        after.battery_threshold_percent,
        after.battery_return_threshold_percent,
    ) {
        return true;
    }
    [
        before.ac_profile_id.as_deref(),
        before.battery_profile_id.as_deref(),
        before.battery_recovery_profile_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|id| {
        let selected_values = |config: &AppConfig| {
            config
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .map(|profile| {
                    (
                        profile.settings.platform_profile.clone(),
                        profile.settings.battery_charge_limit,
                    )
                })
        };
        selected_values(previous) != selected_values(current)
    })
}

fn selected_automation_profile_for_action(
    preferences: &rog_core::AutomationPreferences,
    action: PolicyAction,
) -> Option<&str> {
    match action {
        PolicyAction::ApplyFor(source) => selected_automation_profile_id(preferences, source),
        PolicyAction::ApplyRecovery => preferences.battery_recovery_profile_id.as_deref(),
    }
}

fn action_power_source(action: PolicyAction) -> PowerSource {
    match action {
        PolicyAction::ApplyFor(source) => source,
        PolicyAction::ApplyRecovery => PowerSource::Battery,
    }
}

fn battery_threshold_action(
    policy: &mut PolicyState,
    now_boottime_ms: u64,
    preferences: &rog_core::AutomationPreferences,
    telemetry: &TelemetrySnapshot,
    sample_is_usable: bool,
) -> Vec<PolicyAction> {
    if !sample_is_usable
        || telemetry.power_source != Some(PowerSource::Battery)
        || policy.stable_power_source() != Some(PowerSource::Battery)
    {
        return policy.observe_battery_threshold(now_boottime_ms, None, 1, None, false);
    }
    let Some(lower) = preferences.battery_threshold_percent else {
        return policy.observe_battery_threshold(now_boottime_ms, None, 1, None, false);
    };
    policy.observe_battery_threshold(
        now_boottime_ms,
        telemetry.battery_percent,
        lower,
        preferences.battery_return_threshold_percent,
        preferences.battery_recovery_profile_id.is_some(),
    )
}

fn automation_profile<'a>(config: &'a AppConfig, id: &str) -> Option<&'a NamedProfile> {
    config.profiles.iter().find(|profile| profile.id == id)
}

fn battery_automation_requires_authorization(backend: &str, direct_writable: bool) -> bool {
    backend == "power_supply_sysfs" && !direct_writable
}

fn automation_result_state(results: &[String], blocked: bool) -> &'static str {
    if results.iter().any(|line| line.starts_with("failed:")) {
        "error"
    } else if blocked {
        "blocked"
    } else if results.iter().any(|line| line.starts_with("pending:")) {
        "retry_wait"
    } else {
        "monitoring"
    }
}

fn automation_skipped_components(settings: &ProfileSettings) -> Vec<&'static str> {
    let mut skipped = Vec::new();
    if settings.gpu_mode.is_some() {
        skipped.push("pending/skipped: GPU mode changes may require logout or reboot and need manual confirmation");
    }
    if !settings.fan_controls.is_empty() {
        skipped.push("skipped: fan controls require an explicit supervised manual Apply");
    }
    if settings.lighting.is_some() {
        skipped.push("skipped: lighting automation is disabled to avoid PolicyKit prompts and unobservable HID writes");
    }
    skipped
}

fn planned_component_results(
    profile: &NamedProfile,
    blocked_reason: &str,
) -> Vec<ComponentOutcome> {
    let mut results = Vec::new();
    if profile.settings.platform_profile.is_some() {
        results.push(ComponentOutcome {
            component: "platform_profile",
            state: "blocked",
            detail: blocked_reason.into(),
        });
    }
    if profile.settings.battery_charge_limit.is_some() {
        results.push(ComponentOutcome {
            component: "battery_charge_limit",
            state: "blocked",
            detail: blocked_reason.into(),
        });
    }
    results.extend(
        automation_skipped_components(&profile.settings)
            .into_iter()
            .map(|detail| ComponentOutcome {
                component: "unsupported_profile_field",
                state: "skipped",
                detail: detail.to_owned(),
            }),
    );
    results
}

fn pending_component_results(profile: &NamedProfile) -> Vec<ComponentOutcome> {
    let mut results = Vec::new();
    if profile.settings.platform_profile.is_some() {
        results.push(ComponentOutcome {
            component: "platform_profile",
            state: "pending",
            detail: "requested; awaiting verified backend readback".into(),
        });
    }
    if profile.settings.battery_charge_limit.is_some() {
        results.push(ComponentOutcome {
            component: "battery_charge_limit",
            state: "pending",
            detail: "requested; awaiting verified backend readback".into(),
        });
    }
    results.extend(
        automation_skipped_components(&profile.settings)
            .into_iter()
            .map(|detail| ComponentOutcome {
                component: "unsupported_profile_field",
                state: "skipped",
                detail: detail.into(),
            }),
    );
    results
}

fn component_outcomes_from_lines(lines: &[String]) -> Vec<ComponentOutcome> {
    lines
        .iter()
        .map(|line| {
            let (component, state) = if line.contains("platform profile") {
                ("platform_profile", component_result_state(line))
            } else if line.contains("battery limit") {
                ("battery_charge_limit", component_result_state(line))
            } else if line.starts_with("skipped:") || line.starts_with("pending/skipped:") {
                ("unsupported_profile_field", "skipped")
            } else {
                ("automation", component_result_state(line))
            };
            ComponentOutcome {
                component,
                state,
                detail: line.clone(),
            }
        })
        .collect()
}

fn record_stale_automation_completion(status: &mut AutomationRuntimeStatus, result: &[String]) {
    match status.state {
        "monitoring" if status.retry_status == "not scheduled; automation rules changed" => {
            status.retry_status = "stale operation completed after automation rules changed".into();
            status.explanation = "A prior automation operation completed after its rules changed. Component readbacks are shown, but the old preset is not considered current.".into();
        }
        "manual_override" | "disabled" => {}
        _ => return,
    }
    status.component_results = component_outcomes_from_lines(result);
    status.last_result = format!(
        "Completed prior operation (stale configuration): {}",
        result.join("; ")
    );
}

fn component_result_state(line: &str) -> &'static str {
    if line.contains("unchanged (readback matches)") {
        "unchanged_confirmed"
    } else if line.contains("applied and read back") {
        "confirmed"
    } else if line.starts_with("blocked:") || line.starts_with("authorization required:") {
        "blocked"
    } else if line.starts_with("failed:") {
        "failed"
    } else if line.starts_with("skipped:") || line.starts_with("pending/skipped:") {
        "skipped"
    } else {
        "pending"
    }
}

struct ProviderRetry {
    next_attempt: Instant,
    delay: Duration,
}

impl ProviderRetry {
    fn new(now: Instant) -> Self {
        Self {
            next_attempt: now,
            delay: Duration::from_secs(1),
        }
    }

    fn failed(&mut self, now: Instant) {
        self.next_attempt = now + self.delay;
        self.delay = (self.delay * 2).min(Duration::from_secs(30));
    }

    fn succeeded(&mut self, now: Instant) {
        self.next_attempt = now;
        self.delay = Duration::from_secs(1);
    }

    fn seconds_until_retry(&self, now: Instant) -> u64 {
        let wait = self.next_attempt.saturating_duration_since(now);
        wait.as_secs() + u64::from(wait.subsec_nanos() > 0)
    }
}

async fn reconnect_optional_provider<T, E, Connect, ConnectFuture>(
    provider: &mut Option<T>,
    retry: &mut ProviderRetry,
    now: Instant,
    connect: Connect,
) -> Result<bool, String>
where
    E: std::fmt::Display,
    Connect: FnOnce() -> ConnectFuture,
    ConnectFuture: Future<Output = Result<T, E>>,
{
    if provider.is_some() || now < retry.next_attempt {
        return Ok(false);
    }
    match connect().await {
        Ok(connected) => {
            *provider = Some(connected);
            Ok(true)
        }
        Err(error) => {
            retry.failed(now);
            Err(error.to_string())
        }
    }
}

async fn initialize_optional_provider<T, E, Connect, ConnectFuture>(
    now: Instant,
    connect: Connect,
) -> (Option<T>, ProviderRetry, Option<String>)
where
    E: std::fmt::Display,
    Connect: FnOnce() -> ConnectFuture,
    ConnectFuture: Future<Output = Result<T, E>>,
{
    let mut provider = None;
    let mut retry = ProviderRetry::new(now);
    let error = reconnect_optional_provider(&mut provider, &mut retry, now, connect)
        .await
        .err();
    (provider, retry, error)
}

fn apply_upower_status(telemetry: &mut TelemetrySnapshot, status: Option<UPowerStatus>) {
    let Some(status) = status else {
        return;
    };
    telemetry.power_source = status.power_source;
    telemetry.battery_percent = status.battery_percent;
    telemetry.ac_online = status.ac_online;
    telemetry.battery_state = status.battery_state.or(telemetry.battery_state);
    telemetry.battery_health_percent = status
        .battery_health_percent
        .or(telemetry.battery_health_percent);
    telemetry.battery_capacity = status.battery_capacity.or(telemetry.battery_capacity);
    telemetry.battery_cycle_count = status.battery_cycle_count.or(telemetry.battery_cycle_count);
    telemetry.battery_charge_power_w = status
        .battery_charge_power_w
        .or(telemetry.battery_charge_power_w);
    telemetry.battery_discharge_power_w = status
        .battery_discharge_power_w
        .or(telemetry.battery_discharge_power_w);
    telemetry.battery_time_to_empty_s = status.battery_time_to_empty_s;
    telemetry.battery_time_to_full_s = status.battery_time_to_full_s;
    telemetry.timestamp_ms = telemetry.timestamp_ms.max(status.timestamp_ms);
}

#[derive(Debug, Clone, Default)]
struct NativeLightingState {
    request: Option<LightingApplyRequest>,
    outcome: Option<LightingApplyOutcome>,
}

#[derive(Debug, Clone)]
struct CpuPrivilegeState {
    status: rog_core::PrivilegedStatus,
    authorization: CpuAuthorization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CpuWriteSource {
    Direct,
    Privileged,
}

async fn with_privileged_fallback<D, P, F>(
    direct: D,
    privileged: P,
) -> rog_core::RogResult<CpuWriteSource>
where
    D: FnOnce() -> rog_core::RogResult<()>,
    P: FnOnce() -> F,
    F: Future<Output = Result<(), rog_core::PrivilegedError>>,
{
    match direct() {
        Ok(()) => Ok(CpuWriteSource::Direct),
        Err(rog_core::RogError::PermissionDenied(_)) => {
            privileged().await.map_err(map_privileged_cpu_error)?;
            Ok(CpuWriteSource::Privileged)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
async fn with_fan_privileged_fallback<D, P, F>(
    direct: D,
    privileged: P,
) -> rog_core::RogResult<CpuWriteSource>
where
    D: FnOnce() -> rog_core::RogResult<()>,
    P: FnOnce() -> F,
    F: Future<Output = Result<(), rog_core::PrivilegedError>>,
{
    match direct() {
        Ok(()) => Ok(CpuWriteSource::Direct),
        Err(rog_core::RogError::PermissionDenied(_)) => {
            privileged().await.map_err(map_privileged_fan_error)?;
            Ok(CpuWriteSource::Privileged)
        }
        Err(error) => Err(error),
    }
}

fn map_privileged_cpu_error(error: rog_core::PrivilegedError) -> rog_core::RogError {
    use rog_core::PrivilegedErrorCode as Code;
    match error.code {
        Code::NotAuthorized => rog_core::RogError::PermissionDenied(error.message),
        Code::NotSupported => rog_core::RogError::NotSupported(error.message),
        Code::InvalidInput => rog_core::RogError::InvalidInput(error.message),
        Code::HardwareUnavailable => rog_core::RogError::TemporarilyUnavailable(error.message),
        Code::PermissionDenied => rog_core::RogError::PermissionDenied(error.message),
        Code::BackendFailure => rog_core::RogError::TemporarilyUnavailable(
            "the privileged CPU helper is unavailable".to_string(),
        ),
        Code::Unexpected => rog_core::RogError::Unexpected(
            "the privileged CPU helper failed unexpectedly".to_string(),
        ),
    }
}

fn map_privileged_fan_error(error: rog_core::PrivilegedError) -> rog_core::RogError {
    use rog_core::PrivilegedErrorCode as Code;
    match error.code {
        Code::NotAuthorized => {
            rog_core::RogError::PermissionDenied(format!("fan control: {}", error.message))
        }
        Code::NotSupported => rog_core::RogError::NotSupported(error.message),
        Code::InvalidInput => rog_core::RogError::InvalidInput(error.message),
        Code::HardwareUnavailable => rog_core::RogError::TemporarilyUnavailable(error.message),
        Code::PermissionDenied => rog_core::RogError::PermissionDenied(error.message),
        Code::BackendFailure => rog_core::RogError::TemporarilyUnavailable(
            "the privileged fan helper is unavailable; fan telemetry remains available".to_string(),
        ),
        Code::Unexpected => rog_core::RogError::Unexpected(
            "the privileged fan helper failed; Auto restore was attempted".to_string(),
        ),
    }
}

async fn with_fan_curve_recovery<P, F>(privileged: P) -> rog_core::RogResult<CpuWriteSource>
where
    P: FnOnce() -> F,
    F: Future<Output = Result<(), rog_core::PrivilegedError>>,
{
    privileged().await.map_err(map_privileged_fan_error)?;
    Ok(CpuWriteSource::Privileged)
}

async fn restore_fans_without_prompt() -> rog_core::RogResult<()> {
    privileged_client::recover_fans_if_armed()
        .await
        .map_err(map_privileged_fan_error)
}

fn unresolved_owned_fan_curves(owned_fan_ids: &[String], fans: &[FanInfo]) -> Vec<String> {
    owned_fan_ids
        .iter()
        .filter(|fan_id| {
            !fans.iter().any(|fan| {
                fan.id == **fan_id
                    && fan
                        .curve_readback
                        .as_ref()
                        .is_some_and(|readback| readback.enable_mode == 2)
            })
        })
        .cloned()
        .collect()
}

fn fan_recovery_confirmed(owned_fan_ids: &[String], fans: &[FanInfo]) -> bool {
    !owned_fan_ids.is_empty() && unresolved_owned_fan_curves(owned_fan_ids, fans).is_empty()
}

// shortcut: sensor timestamps are unavailable, so freshness cannot be checked until telemetry exposes per-sensor ages.
fn fan_safety_temperature_missing(
    owned_fan_ids: &[String],
    cpu_temp_c: Option<f32>,
    gpu_temp_c: Option<f32>,
) -> bool {
    let valid = |temp: Option<f32>| {
        temp.is_some_and(|value| value.is_finite() && (0.0..=150.0).contains(&value))
    };
    if owned_fan_ids.is_empty() {
        return !valid(cpu_temp_c) && !valid(gpu_temp_c);
    }
    owned_fan_ids.iter().any(|fan_id| match fan_id.as_str() {
        "asus-wmi:cpu" => !valid(cpu_temp_c),
        "asus-wmi:gpu" => !valid(gpu_temp_c),
        // No approved role-specific temperature mapping exists for Mid or unknown channels.
        _ => true,
    })
}

fn fan_safety_sensor_missing(owned_fan_ids: &[String], fans: &[FanInfo]) -> bool {
    owned_fan_ids.iter().any(|fan_id| {
        !fans.iter().any(|fan| {
            fan.id == *fan_id
                && fan.rpm_readable
                && fan.current_rpm.is_some()
                && fan.freshness == "fresh"
                && fan.telemetry_reason == "source_freshness_verified"
        })
    })
}

fn map_privileged_lighting_error(error: rog_core::PrivilegedError) -> rog_core::RogError {
    use rog_core::PrivilegedErrorCode as Code;
    match error.code {
        Code::NotAuthorized => {
            rog_core::RogError::PermissionDenied(format!("keyboard lighting: {}", error.message))
        }
        Code::NotSupported => rog_core::RogError::NotSupported(error.message),
        Code::InvalidInput => rog_core::RogError::InvalidInput(error.message),
        Code::HardwareUnavailable => rog_core::RogError::TemporarilyUnavailable(error.message),
        Code::PermissionDenied => rog_core::RogError::PermissionDenied(error.message),
        Code::BackendFailure => rog_core::RogError::TemporarilyUnavailable(
            "the privileged lighting helper is unavailable".to_string(),
        ),
        Code::Unexpected => rog_core::RogError::Unexpected(
            "the privileged lighting operation failed safely".to_string(),
        ),
    }
}

fn map_privileged_battery_error(error: rog_core::PrivilegedError) -> rog_core::RogError {
    use rog_core::PrivilegedErrorCode as Code;
    match error.code {
        Code::NotAuthorized => {
            rog_core::RogError::PermissionDenied(format!("battery control: {}", error.message))
        }
        Code::NotSupported => rog_core::RogError::NotSupported(error.message),
        Code::InvalidInput => rog_core::RogError::InvalidInput(error.message),
        Code::HardwareUnavailable => rog_core::RogError::TemporarilyUnavailable(error.message),
        Code::PermissionDenied => rog_core::RogError::PermissionDenied(error.message),
        Code::BackendFailure => rog_core::RogError::TemporarilyUnavailable(
            "the privileged battery helper is unavailable".to_string(),
        ),
        Code::Unexpected => rog_core::RogError::Unexpected(
            "the privileged battery write or readback failed".to_string(),
        ),
    }
}

async fn with_lighting_privileged_fallback<D, P, F>(
    direct: D,
    privileged: P,
) -> rog_core::RogResult<CpuWriteSource>
where
    D: FnOnce() -> rog_core::RogResult<()>,
    P: FnOnce() -> F,
    F: Future<Output = Result<(), rog_core::PrivilegedError>>,
{
    match direct() {
        Ok(()) => Ok(CpuWriteSource::Direct),
        Err(rog_core::RogError::PermissionDenied(_)) => {
            privileged().await.map_err(map_privileged_lighting_error)?;
            Ok(CpuWriteSource::Privileged)
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone)]
struct ControlState {
    profile: Option<PerformanceProfile>,
    gpu_mode: Option<GpuMode>,
    battery_limit: Option<BatteryLimitPercent>,
    fan_sync_enabled: bool,
    fan_mode: FanControlMode,
    fan_curve_owned_fan_ids: Vec<String>,
    fan_last_action: Option<String>,
    fan_boost_until_ms: Option<u64>,
}

impl Default for ControlState {
    fn default() -> Self {
        Self {
            profile: None,
            gpu_mode: None,
            battery_limit: None,
            fan_sync_enabled: false,
            fan_mode: FanControlMode::Auto,
            fan_curve_owned_fan_ids: Vec::new(),
            fan_last_action: None,
            fan_boost_until_ms: None,
        }
    }
}

#[derive(Debug, Clone)]
struct RogHelperDaemon {
    state: Arc<SharedState>,
    kbd_backlight: Option<KbdBacklightSysfs>,
    kbd_backlight_detected: bool,
    kbd_backlight_probe_error: Option<String>,
    aura: Option<AuraProvider>,
    aura_probe_diagnostics: AuraProbeDiagnostics,
    native_aura_hid: AuraHidScan,
    asusd: Option<AsusdPlatformProvider>,
    supergfx: Option<SupergfxProvider>,
    cpu: CpuTelemetryProvider,
    hwmon: HwmonTelemetryProvider,
    battery_charge_limit: Option<BatteryChargeLimitControl>,
}

impl RogHelperDaemon {
    fn observe_battery_freshness(
        &self,
        sample: Option<rog_providers::upower::BatterySourceSample>,
        telemetry_source: Option<PowerSource>,
        boottime_ms: Option<u64>,
        now_epoch_secs: Option<u64>,
    ) -> FreshnessDecision {
        let _write_intent = self
            .state
            .automation_write_gate
            .lock()
            .expect("automation write lock poisoned");
        let observation = sample.map(|sample| FreshnessSample {
            source: sample.source,
            update_time_secs: sample.update_time_secs,
            source_consistent: telemetry_source == Some(sample.source),
            fresh: boottime_ms.is_some_and(|now| sample.is_fresh_at(now)),
        });
        let mut barrier = self
            .state
            .power_freshness
            .lock()
            .expect("power freshness mutex poisoned");
        let decision = barrier.observe(observation, now_epoch_secs.unwrap_or(u64::MAX));
        if matches!(decision, FreshnessDecision::Invalidated { .. }) {
            self.state
                .automation_generation
                .fetch_add(1, Ordering::AcqRel);
        }
        drop(barrier);
        if matches!(decision, FreshnessDecision::Invalidated { .. }) {
            self.cancel_automation_after_power_invalidation("power sample or source changed");
        }
        decision
    }

    fn invalidate_power_freshness(&self, event: FreshnessEvent, label: &'static str) {
        let _write_intent = self
            .state
            .automation_write_gate
            .lock()
            .expect("automation write lock poisoned");
        let mut barrier = self
            .state
            .power_freshness
            .lock()
            .expect("power freshness mutex poisoned");
        let decision = barrier.invalidate(event, now_epoch_secs().unwrap_or(u64::MAX));
        if matches!(decision, FreshnessDecision::Invalidated { .. }) {
            self.state
                .automation_generation
                .fetch_add(1, Ordering::AcqRel);
        }
        drop(barrier);
        if matches!(decision, FreshnessDecision::Invalidated { .. }) {
            self.cancel_automation_after_power_invalidation(label);
        }
    }

    fn observe_sleep_signal(&self, preparing: bool) {
        let _write_intent = self
            .state
            .automation_write_gate
            .lock()
            .expect("automation write lock poisoned");
        let mut barrier = self
            .state
            .power_freshness
            .lock()
            .expect("power freshness mutex poisoned");
        let decision = barrier.prepare_for_sleep(preparing, now_epoch_secs().unwrap_or(u64::MAX));
        if matches!(decision, FreshnessDecision::Invalidated { .. }) {
            self.state
                .automation_generation
                .fetch_add(1, Ordering::AcqRel);
        }
        drop(barrier);
        if matches!(decision, FreshnessDecision::Invalidated { .. }) {
            self.cancel_automation_after_power_invalidation(if preparing {
                "system suspend signal"
            } else {
                "system resume signal"
            });
        }
    }

    fn cancel_automation_after_power_invalidation(&self, reason: &'static str) {
        let now = rog_providers::upower::clock_boottime_ms().unwrap_or_default();
        let config = self.read_config();
        let mut policy = self.state.policy.write().expect("rwlock poisoned");
        policy.set_enabled(config.automation.enabled);
        policy.set_manual_override(config.automation.manual_override);
        policy.observe_power_source(now, None);
        let (lower, upper) = config
            .automation
            .battery_threshold_percent
            .map(|lower| (lower, config.automation.battery_return_threshold_percent))
            .unwrap_or((1, None));
        policy.observe_battery_threshold(
            now,
            None,
            lower,
            upper,
            config.automation.battery_recovery_profile_id.is_some(),
        );
        drop(policy);
        *self.state.automation_retry.lock().expect("mutex poisoned") =
            AutomationRetryRuntime::default();
        let mut status = self
            .state
            .automation_status
            .write()
            .expect("rwlock poisoned");
        status.pending_profile_id = None;
        status.retry_status = "cancelled; waiting for post-event battery refresh".into();
        status.source_freshness = format!("awaiting post-event refresh: {reason}");
        status.last_result = "No hardware settings were changed automatically.".into();
        if config.automation.enabled && !config.automation.manual_override {
            status.state = "blocked";
            status.explanation = format!(
                "Battery-dependent automation is blocked after {reason}; a newer physical battery UpdateTime and a fresh stable dwell are required."
            );
        }
    }

    fn battery_freshness_barrier_allows(
        &self,
        sample: Option<rog_providers::upower::BatterySourceSample>,
        telemetry_source: Option<PowerSource>,
        boottime_ms: Option<u64>,
    ) -> bool {
        let (Some(sample), Some(now)) = (sample, boottime_ms) else {
            return false;
        };
        self.state
            .power_freshness
            .lock()
            .expect("power freshness mutex poisoned")
            .is_eligible(FreshnessSample {
                source: sample.source,
                update_time_secs: sample.update_time_secs,
                source_consistent: telemetry_source == Some(sample.source),
                fresh: sample.is_fresh_at(now),
            })
    }

    fn invalidate_automation_runtime(&self, automation: &rog_core::AutomationPreferences) {
        self.state
            .automation_generation
            .fetch_add(1, Ordering::AcqRel);
        self.state
            .policy
            .write()
            .expect("rwlock poisoned")
            .reset_for_reconfiguration();
        *self.state.automation_retry.lock().expect("mutex poisoned") =
            AutomationRetryRuntime::default();
        let mut status = self
            .state
            .automation_status
            .write()
            .expect("rwlock poisoned");
        status.last_profile_id = None;
        status.pending_profile_id = None;
        status.component_results.clear();
        status.retry_status = if !automation.enabled {
            "cancelled because automation was disabled".into()
        } else if automation.manual_override {
            "cancelled by manual override".into()
        } else {
            "not scheduled; automation rules changed".into()
        };
        status.last_result =
            "Prior preset confirmation cleared after an automation rule change.".into();
        if !automation.enabled {
            status.state = "disabled";
            status.explanation =
                "Automation was disabled; completed component readbacks remain visible.".into();
        } else if automation.manual_override {
            status.state = "manual_override";
            status.explanation = "Automation is paused by manual override; completed component readbacks remain visible.".into();
        } else {
            status.state = "monitoring";
            status.explanation =
                "Automation rules changed; waiting for a fresh stable source and threshold dwell."
                    .into();
        }
    }

    fn begin_component_retry(
        &self,
        component: &'static str,
        desired_key: &str,
        action: PolicyAction,
        profile_id: &str,
        generation: u64,
        now_boottime_ms: u64,
    ) -> bool {
        let source = action_power_source(action);
        let mut runtime = self.state.automation_retry.lock().expect("mutex poisoned");
        let target = AutomationRetryTarget {
            action,
            profile_id: profile_id.into(),
            generation,
        };
        if runtime.target.as_ref() != Some(&target) {
            runtime.target = Some(target);
            runtime.components.clear();
        }
        let state = runtime.components.entry(component).or_default();
        if !state.ready_for(desired_key, source, generation, now_boottime_ms) {
            return false;
        }
        state.started();
        true
    }

    fn finish_component_retry(&self, component: &'static str, outcome: &ComponentOutcome) {
        let now = rog_providers::upower::clock_boottime_ms().ok();
        let mut runtime = self.state.automation_retry.lock().expect("mutex poisoned");
        match outcome.state {
            "confirmed" | "unchanged_confirmed" => {
                if let Some(state) = runtime.components.get_mut(component) {
                    state.confirmed();
                }
            }
            "failed" => {
                if let (Some(state), Some(now)) = (runtime.components.get_mut(component), now) {
                    state.failed_at(now);
                } else {
                    *runtime = AutomationRetryRuntime::default();
                }
            }
            "pending" => {}
            _ => *runtime = AutomationRetryRuntime::default(),
        }
    }

    fn component_retry_confirmed(&self, component: &'static str) -> bool {
        self.state
            .automation_retry
            .lock()
            .expect("mutex poisoned")
            .components
            .get(component)
            .is_some_and(ComponentRetryState::is_confirmed)
    }

    fn retry_action_if_due(
        &self,
        config: &AppConfig,
        telemetry: &TelemetrySnapshot,
        generation: u64,
        now_boottime_ms: u64,
    ) -> Option<PolicyAction> {
        let source = telemetry.power_source?;
        if self
            .state
            .policy
            .read()
            .expect("rwlock poisoned")
            .stable_power_source()
            != Some(source)
        {
            *self.state.automation_retry.lock().expect("mutex poisoned") =
                AutomationRetryRuntime::default();
            return None;
        }
        let mut runtime = self.state.automation_retry.lock().expect("mutex poisoned");
        let target = runtime.target.clone()?;
        if target.generation != generation
            || action_power_source(target.action) != source
            || selected_automation_profile_for_action(&config.automation, target.action)
                != Some(target.profile_id.as_str())
        {
            *runtime = AutomationRetryRuntime::default();
            return None;
        }
        if runtime
            .components
            .values()
            .any(ComponentRetryState::is_failed)
        {
            return None;
        }
        let profile = automation_profile(config, &target.profile_id)?;
        let due = retry_components_due(&mut runtime, profile, source, generation, now_boottime_ms);
        due.then_some(target.action)
    }

    fn automation_retry_status(&self, now_boottime_ms: Option<u64>) -> String {
        let runtime = self.state.automation_retry.lock().expect("mutex poisoned");
        let Some(now_boottime_ms) = now_boottime_ms else {
            return "retries cancelled; CLOCK_BOOTTIME unavailable".into();
        };
        if runtime
            .components
            .values()
            .any(ComponentRetryState::is_failed)
        {
            return "Failed after three attempts".into();
        }
        let next = runtime
            .components
            .iter()
            .filter_map(|(component, state)| {
                state
                    .next_attempt_boottime_ms()
                    .map(|at| (*component, state.attempts(), at))
            })
            .min_by_key(|(_, _, at)| *at);
        match next {
            Some((component, attempts, at)) => format!(
                "{component}: attempt {attempts}/3; retry {}",
                if at <= now_boottime_ms {
                    "due".into()
                } else {
                    format!("in {}s", at.saturating_sub(now_boottime_ms).div_ceil(1_000))
                },
            ),
            None if runtime.target.is_some() => "no retry pending".into(),
            None => "not scheduled".into(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        state: Arc<SharedState>,
        kbd_backlight: Option<KbdBacklightSysfs>,
        kbd_backlight_detected: bool,
        kbd_backlight_probe_error: Option<String>,
        aura: Option<AuraProvider>,
        aura_probe_diagnostics: AuraProbeDiagnostics,
        native_aura_hid: AuraHidScan,
        asusd: Option<AsusdPlatformProvider>,
        supergfx: Option<SupergfxProvider>,
        cpu: CpuTelemetryProvider,
        hwmon: HwmonTelemetryProvider,
        battery_charge_limit: Option<BatteryChargeLimitControl>,
    ) -> Self {
        Self {
            state,
            kbd_backlight,
            kbd_backlight_detected,
            kbd_backlight_probe_error,
            aura,
            aura_probe_diagnostics,
            native_aura_hid,
            asusd,
            supergfx,
            cpu,
            hwmon,
            battery_charge_limit,
        }
    }

    fn read_state(&self) -> AppState {
        self.state.inner.read().expect("rwlock poisoned").clone()
    }

    fn set_telemetry(&self, telemetry: TelemetrySnapshot, warnings: Vec<String>) {
        let _write_gate = self
            .state
            .automation_write_gate
            .lock()
            .expect("write-intent mutex poisoned");
        let mut guard = self.state.inner.write().expect("rwlock poisoned");
        let mut telemetry = telemetry;
        retain_recently_missing_fan_rows(&guard.telemetry, &mut telemetry);
        guard.telemetry = telemetry;
        guard.warnings = warnings;
    }

    fn set_cpu_telemetry(&self, cpu: CpuTelemetry) {
        let mut guard = self.state.inner.write().expect("rwlock poisoned");
        guard.cpu = cpu;
    }

    fn set_cpu_caps(&self, mut caps: CpuCaps) {
        let privilege = self
            .state
            .cpu_privilege
            .read()
            .expect("rwlock poisoned")
            .clone();
        apply_cpu_privilege_to_caps(&mut caps, &privilege);
        let mut guard = self.state.inner.write().expect("rwlock poisoned");
        guard.cpu_caps = caps;
    }

    fn set_fan_state(&self, mut fan_state: FanState) {
        let privilege = self
            .state
            .cpu_privilege
            .read()
            .expect("rwlock poisoned")
            .status
            .clone();
        let authorization = self
            .state
            .fan_authorization
            .read()
            .expect("rwlock poisoned")
            .clone();
        apply_fan_privilege_to_state(&mut fan_state, &privilege, &authorization);
        let control = self.read_control_state();
        let observed_curve = fan_state.fans.iter().any(|fan| {
            fan.curve_readback
                .as_ref()
                .is_some_and(|readback| readback.enable_mode == 1)
        });
        fan_state.sync_enabled = control.fan_sync_enabled;
        if control.fan_mode == FanControlMode::Auto && observed_curve {
            // Report the kernel-observed mode without claiming that this
            // daemon owns a curve configured before it started.
            fan_state.mode = FanControlMode::Curve;
            fan_state.last_action =
                Some("Observed an active backend curve; this daemon did not apply it.".to_string());
        } else {
            fan_state.mode = control.fan_mode;
            fan_state.last_action = control.fan_last_action;
        }
        fan_state.active_boost_until_ms = control.fan_boost_until_ms;
        let mut guard = self.state.inner.write().expect("rwlock poisoned");
        retain_recently_missing_fan_infos(&guard.fan_state, &mut fan_state, now_ms());
        guard.fan_state = fan_state;
        guard.caps.has_fan_reading = guard.fan_state.caps.has_fan_reading;
        guard.caps.has_fan_curves = guard.fan_state.caps.has_fan_curves;
        guard.caps.has_fan_manual_percent = guard.fan_state.caps.has_fan_manual_percent;
        guard.caps.has_fan_manual_rpm_target = guard.fan_state.caps.has_fan_manual_rpm_target;
        guard.caps.has_individual_fan_control = guard.fan_state.caps.has_individual_fan_control;
        guard.caps.has_fan_sync_control = guard.fan_state.caps.has_fan_sync_control;
        guard.caps.has_fan_boost = guard.fan_state.caps.has_fan_boost;
        guard.caps.fan_count = guard.fan_state.caps.fan_count;
        guard.caps.fan_backend = guard.fan_state.caps.fan_backend.clone();
    }

    fn read_control_state(&self) -> ControlState {
        self.state.control.read().expect("rwlock poisoned").clone()
    }

    fn read_config(&self) -> AppConfig {
        self.state.config.read().expect("rwlock poisoned").clone()
    }

    fn pause_automation_for_manual_action(&self) {
        let _write_gate = self
            .state
            .automation_write_gate
            .lock()
            .expect("write-intent mutex poisoned");
        let mut stored = self.state.config.write().expect("rwlock poisoned");
        if !stored.automation.enabled || stored.automation.manual_override {
            return;
        }
        let mut config = stored.clone();
        config.automation.manual_override = true;
        let result = self
            .state
            .config_path
            .as_ref()
            .ok_or_else(|| "configuration path is unavailable".to_string())
            .and_then(|path| save_config_atomic(path, &config));
        if let Err(error) = result {
            warn!(target: "rog_helper::policy", event = "manual_override_persist_failed", %error, "manual override remains active for this daemon session");
        }
        if automation_rules_changed(&stored, &config) {
            self.invalidate_automation_runtime(&config.automation);
        }
        *stored = config;
        drop(stored);
        self.state
            .policy
            .write()
            .expect("rwlock poisoned")
            .set_manual_override(true);
        let mut status = self
            .state
            .automation_status
            .write()
            .expect("rwlock poisoned");
        status.state = "manual_override";
        status.retry_status = "cancelled by manual override".into();
        status.explanation = "Automation paused because a manual hardware control was used. Resume explicitly to continue.".into();
        info!(target: "rog_helper::policy", event = "manual_override", "automatic policy paused by manual hardware control");
    }

    async fn process_automation(
        &self,
        telemetry: &TelemetrySnapshot,
        battery_source_sample: Option<rog_providers::upower::BatterySourceSample>,
    ) {
        let now = rog_providers::upower::clock_boottime_ms().ok();
        let freshness_decision = self.observe_battery_freshness(
            battery_source_sample,
            telemetry.power_source,
            now,
            now_epoch_secs(),
        );
        let sample_eligible = matches!(freshness_decision, FreshnessDecision::Eligible { .. })
            && usable_battery_source_sample(battery_source_sample, telemetry.power_source, now);
        let config = self.read_config();
        if !config.automation.enabled {
            *self.state.automation_retry.lock().expect("mutex poisoned") =
                AutomationRetryRuntime::default();
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "disabled";
            status.retry_status = "not scheduled while automation is disabled".into();
            status.explanation =
                "Automation is disabled; hardware will not be changed automatically.".into();
            return;
        }
        if config.automation.manual_override {
            *self.state.automation_retry.lock().expect("mutex poisoned") =
                AutomationRetryRuntime::default();
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "manual_override";
            status.retry_status = "cancelled by manual override".into();
            status.explanation = "Automation is paused after a manual hardware action. Resume explicitly to continue.".into();
            return;
        }
        if !sample_eligible
            || !self.battery_freshness_barrier_allows(
                battery_source_sample,
                telemetry.power_source,
                now,
            )
        {
            *self.state.automation_retry.lock().expect("mutex poisoned") =
                AutomationRetryRuntime::default();
            let freshness = match freshness_decision {
                FreshnessDecision::AwaitingRefresh { .. } => "awaiting post-event refresh",
                FreshnessDecision::Suspended { .. } => "suspended",
                _ => {
                    battery_source_sample_status(battery_source_sample, telemetry.power_source, now)
                }
            };
            let mut policy = self.state.policy.write().expect("rwlock poisoned");
            policy.set_enabled(config.automation.enabled);
            policy.set_manual_override(config.automation.manual_override);
            policy.observe_power_source(now.unwrap_or_default(), None);
            let (lower, upper) = config
                .automation
                .battery_threshold_percent
                .map(|lower| (lower, config.automation.battery_return_threshold_percent))
                .unwrap_or((1, None));
            policy.observe_battery_threshold(
                now.unwrap_or_default(),
                None,
                lower,
                upper,
                config.automation.battery_recovery_profile_id.is_some(),
            );
            drop(policy);
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "blocked";
            status.source_freshness = freshness.into();
            status.retry_status = "not scheduled while telemetry is invalid".into();
            status.explanation = "Automatic power-source presets are blocked because the physical battery source sample is missing, mismatched, stale, or the monotonic clock is unavailable.".into();
            status.last_result = "No hardware settings were changed automatically.".into();
            return;
        }
        let Some(now) = now else {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "blocked";
            status.explanation =
                "Automation is blocked because CLOCK_BOOTTIME is unavailable.".into();
            status.last_result = "No hardware settings were changed automatically.".into();
            return;
        };
        self.state
            .automation_status
            .write()
            .expect("rwlock poisoned")
            .source_freshness = "fresh".into();
        let actions = {
            let mut policy = self.state.policy.write().expect("rwlock poisoned");
            policy.set_enabled(config.automation.enabled);
            policy.set_manual_override(config.automation.manual_override);
            if config.automation.enabled && !config.automation.manual_override {
                let source_actions = policy.observe_power_source_with_battery_threshold(
                    now,
                    telemetry.power_source,
                    config.automation.battery_threshold_percent.is_some(),
                );
                let threshold_actions = battery_threshold_action(
                    &mut policy,
                    now,
                    &config.automation,
                    telemetry,
                    usable_battery_source_sample(
                        battery_source_sample,
                        telemetry.power_source,
                        Some(now),
                    ),
                );
                if source_actions.is_empty() {
                    threshold_actions
                } else {
                    source_actions
                }
            } else {
                Vec::new()
            }
        };

        let action = actions.into_iter().next().or_else(|| {
            self.retry_action_if_due(
                &config,
                telemetry,
                self.state.automation_generation.load(Ordering::Acquire),
                now,
            )
        });
        let retry_status = self.automation_retry_status(Some(now));
        let Some(action) = action else {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.retry_status = retry_status.clone();
            if !matches!(status.state, "error" | "blocked" | "failed" | "retry_wait") {
                status.state = "monitoring";
            }
            if matches!(status.state, "error" | "retry_wait" | "failed")
                && retry_status != "Failed after three attempts"
                && !retry_status.contains("; retry ")
            {
                status.state = "monitoring";
                status.explanation = "The previous automatic retry was cancelled after its source or safety conditions changed; waiting for a fresh stable transition.".into();
            }
            if matches!(status.state, "error" | "blocked" | "failed" | "retry_wait") {
                return;
            }
            if telemetry.power_source == Some(PowerSource::Battery)
                && config.automation.battery_recovery_profile_id.is_none()
                && config
                    .automation
                    .battery_return_threshold_percent
                    .zip(telemetry.battery_percent)
                    .is_some_and(|(upper, percent)| {
                        percent.is_finite() && percent >= f32::from(upper)
                    })
            {
                status.state = "blocked";
                status.explanation =
                    "The upper battery threshold was reached, but no recovery preset is selected."
                        .into();
                status.last_result =
                    "No recovery preset is selected; no hardware settings were changed.".into();
                return;
            }
            status.explanation = if !POWER_SOURCE_AUTOMATION_ENABLED {
                "Automatic hardware writes remain disabled pending verified transition and resume safeguards.".into()
            } else if telemetry.power_source.is_none() {
                "Monitoring; waiting for a reliable AC/Battery reading.".into()
            } else if self
                .state
                .policy
                .read()
                .expect("rwlock poisoned")
                .stable_power_source()
                .is_none()
            {
                "Monitoring; waiting for the power source to remain stable for five seconds.".into()
            } else {
                let policy = self.state.policy.read().expect("rwlock poisoned");
                if policy.stable_power_source() == Some(PowerSource::Battery)
                    && config.automation.battery_threshold_percent.is_some()
                    && telemetry
                        .battery_percent
                        .is_some_and(|percent| percent.is_finite())
                {
                    "Monitoring battery hysteresis; the active preset is held between thresholds. After restart or resume, no preset is selected in the hysteresis band.".into()
                } else {
                    "Monitoring the stable power source; no rule transition is pending.".into()
                }
            };
            return;
        };
        let source = match action {
            PolicyAction::ApplyFor(source) => source,
            PolicyAction::ApplyRecovery => PowerSource::Battery,
        };
        let profile_id = selected_automation_profile_for_action(&config.automation, action);

        let Some(profile_id) = profile_id else {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "blocked";
            status.last_transition_ms = Some(now);
            status.pending_profile_id = None;
            status.explanation = format!("{source:?} rule has no selected saved preset.");
            status.last_result = "No hardware settings were changed.".into();
            warn!(target: "rog_helper::policy", event = "blocked", power_source = ?source, reason = "no preset selected", "automatic rule could not be resolved");
            return;
        };
        let profile = automation_profile(&config, profile_id);
        let Some(profile) = profile else {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "blocked";
            status.last_transition_ms = Some(now);
            status.pending_profile_id = Some(profile_id.into());
            status.explanation = format!("Selected saved preset '{profile_id}' no longer exists.");
            status.last_result =
                "No hardware settings were changed. Select an existing preset.".into();
            warn!(target: "rog_helper::policy", event = "blocked", power_source = ?source, preset_id = %profile_id, reason = "preset missing", "automatic preset could not be resolved");
            return;
        };

        if !POWER_SOURCE_AUTOMATION_ENABLED {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "blocked";
            status.last_transition_ms = Some(now_ms());
            status.pending_profile_id = Some(profile.id.clone());
            status.component_results =
                planned_component_results(profile, "automatic hardware writes are disabled");
            status.retry_status = "disabled by safety write gate".into();
            status.explanation = format!("A stable {source:?} preset transition was detected, but automatic hardware writes remain disabled pending verified transition and resume safeguards.");
            status.last_result = "No hardware settings were changed automatically.".into();
            return;
        }

        {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "applying";
            status.last_transition_ms = Some(now);
            status.pending_profile_id = Some(profile.id.clone());
            status.component_results = pending_component_results(profile);
            status.retry_status = "attempt 1 pending; automatic writes are safety-gated".into();
            status.explanation = format!(
                "Applying the safe automatic subset of '{}' for {source:?}.",
                profile.name
            );
        }
        info!(target: "rog_helper::policy", event = "trigger", power_source = ?source, preset_id = %profile.id, "stable power-source rule activated");
        let operation_generation = self.state.automation_generation.load(Ordering::Acquire);
        let control_guard = self.state.hardware_control_lock.lock().await;
        let current_config = self.read_config();
        if !current_config.automation.enabled || current_config.automation.manual_override {
            drop(control_guard);
            return;
        }
        let (result, blocked) = self
            .apply_automation_profile(
                profile,
                action,
                battery_source_sample,
                operation_generation,
                now,
            )
            .await;
        drop(control_guard);
        if self.state.automation_generation.load(Ordering::Acquire) != operation_generation {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            if self.state.automation_generation.load(Ordering::Acquire) != operation_generation {
                record_stale_automation_completion(&mut status, &result);
            }
            info!(target: "rog_helper::policy", event = "stale_apply_result", preset_id = %profile.id, result = %result.join("; "), "prior automation operation completed after invalidation");
            return;
        }
        let latest_automation = self.read_config().automation;
        if !latest_automation.enabled {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "disabled";
            status.retry_status = "cancelled because automation was disabled".into();
            status.explanation = "Automation was disabled while this rule was running; remaining settings were not applied.".into();
            status.last_result = result.join("; ");
            status.component_results = component_outcomes_from_lines(&result);
            status.pending_profile_id = Some(profile.id.clone());
            return;
        }
        if latest_automation.manual_override {
            let mut status = self
                .state
                .automation_status
                .write()
                .expect("rwlock poisoned");
            status.state = "manual_override";
            status.retry_status = "cancelled by manual override".into();
            status.last_result = result.join("; ");
            status.component_results = component_outcomes_from_lines(&result);
            status.pending_profile_id = Some(profile.id.clone());
            status.explanation = "Automation was paused during an operation; completed components retain their readback result and remaining operations were cancelled.".into();
            return;
        }
        let retry_status =
            self.automation_retry_status(rog_providers::upower::clock_boottime_ms().ok());
        let mut state = automation_result_state(&result, blocked);
        if retry_status == "Failed after three attempts" {
            state = "failed";
        } else if state == "error" && retry_status.contains("; retry ") {
            state = "retry_wait";
        }
        let summary = if result.is_empty() {
            "Preset contains no safely automatable settings.".into()
        } else {
            result.join("; ")
        };
        let applied = result
            .iter()
            .filter(|line| line.contains(" applied and read back"))
            .collect::<Vec<_>>();
        let unchanged = result
            .iter()
            .filter(|line| line.contains(" unchanged (readback matches)"))
            .collect::<Vec<_>>();
        let skipped = result
            .iter()
            .filter(|line| line.starts_with("skipped:") || line.starts_with("pending/skipped:"))
            .collect::<Vec<_>>();
        let failed = result
            .iter()
            .filter(|line| line.starts_with("failed:"))
            .collect::<Vec<_>>();
        let authorization_state = if result
            .iter()
            .any(|line| line.starts_with("authorization required:"))
        {
            "required_not_requested"
        } else {
            "not_requested"
        };
        let mut status = self
            .state
            .automation_status
            .write()
            .expect("rwlock poisoned");
        status.state = state;
        status.retry_status = retry_status;
        status.last_result = summary.clone();
        status.component_results = component_outcomes_from_lines(&result);
        if state == "monitoring" {
            status.last_profile_id = Some(profile.id.clone());
            status.pending_profile_id = None;
        } else {
            status.pending_profile_id = Some(profile.id.clone());
        }
        status.explanation = if state == "monitoring" {
            format!("Automatic {source:?} rule processed; skipped components remain unchanged.")
        } else {
            format!(
                "Automatic {source:?} rule was not fully applied; review the component results."
            )
        };
        info!(target: "rog_helper::policy", event = "apply_result", power_source = ?source, preset_id = %profile.id, applied = ?applied, unchanged = ?unchanged, skipped = ?skipped, failed = ?failed, authorization_state, result = %summary, "automatic profile processing completed");
    }

    fn automation_operation_preflight(
        &self,
        profile: &NamedProfile,
        action: PolicyAction,
        sample: Option<rog_providers::upower::BatterySourceSample>,
        generation: u64,
        component: &str,
    ) -> Result<(), String> {
        if self.state.automation_generation.load(Ordering::Acquire) != generation {
            return Err("automation configuration changed".into());
        }
        let config = self.read_config();
        if !config.automation.enabled || config.automation.manual_override {
            return Err("automation is disabled or manually paused".into());
        }
        if selected_automation_profile_for_action(&config.automation, action)
            != Some(profile.id.as_str())
        {
            return Err("selected preset changed".into());
        }
        let Some(current_profile) = automation_profile(&config, &profile.id) else {
            return Err("selected preset no longer exists".into());
        };
        if current_profile.settings.platform_profile != profile.settings.platform_profile
            || current_profile.settings.battery_charge_limit
                != profile.settings.battery_charge_limit
        {
            return Err("automated preset settings changed".into());
        }
        let telemetry = self.read_state().telemetry;
        let expected_source = match action {
            PolicyAction::ApplyFor(source) => source,
            PolicyAction::ApplyRecovery => PowerSource::Battery,
        };
        if telemetry.power_source != Some(expected_source)
            || self
                .state
                .policy
                .read()
                .expect("rwlock poisoned")
                .stable_power_source()
                != Some(expected_source)
        {
            return Err("power source is no longer stable".into());
        }
        let now = rog_providers::upower::clock_boottime_ms()
            .map_err(|error| format!("CLOCK_BOOTTIME unavailable: {error}"))?;
        if !usable_battery_source_sample(sample, telemetry.power_source, Some(now))
            || !self.battery_freshness_barrier_allows(sample, telemetry.power_source, Some(now))
        {
            return Err("physical battery source sample is missing, inconsistent, or stale".into());
        }
        let threshold_matches = match action {
            PolicyAction::ApplyFor(PowerSource::Ac) => true,
            PolicyAction::ApplyFor(PowerSource::Battery) => config
                .automation
                .battery_threshold_percent
                .is_none_or(|lower| {
                    telemetry
                        .battery_percent
                        .is_some_and(|percent| percent.is_finite() && percent <= f32::from(lower))
                }),
            PolicyAction::ApplyRecovery => config
                .automation
                .battery_return_threshold_percent
                .zip(telemetry.battery_percent)
                .is_some_and(|(upper, percent)| {
                    config.automation.battery_recovery_profile_id.as_deref()
                        == Some(profile.id.as_str())
                        && percent.is_finite()
                        && percent >= f32::from(upper)
                }),
        };
        if !threshold_matches {
            return Err("battery threshold no longer matches the selected preset".into());
        }
        if component == "battery_charge_limit"
            && battery_automation_requires_authorization(
                &self.read_state().caps.battery_limit_backend,
                self.battery_charge_limit
                    .as_ref()
                    .is_some_and(BatteryChargeLimitControl::can_write_directly),
            )
        {
            return Err("battery-limit automation would require an authorization prompt".into());
        }
        match component {
            "platform_profile"
                if profile.settings.platform_profile.is_some() && self.asusd.is_some() => {}
            "battery_charge_limit"
                if profile.settings.battery_charge_limit.is_some()
                    && ((self.read_state().caps.battery_limit_backend == "asusd"
                        && self.asusd.is_some())
                        || (self.read_state().caps.battery_limit_backend
                            == "power_supply_sysfs"
                            && self
                                .battery_charge_limit
                                .as_ref()
                                .is_some_and(BatteryChargeLimitControl::can_write_directly))) => {}
            _ => return Err("approved noninteractive backend capability is unavailable".into()),
        }
        Ok(())
    }

    async fn apply_automation_profile(
        &self,
        profile: &NamedProfile,
        action: PolicyAction,
        sample: Option<rog_providers::upower::BatterySourceSample>,
        generation: u64,
        now_boottime_ms: u64,
    ) -> (Vec<String>, bool) {
        let mut results = Vec::new();
        let mut blocked = false;
        if let Some(desired) = profile.settings.platform_profile.clone() {
            let retry_time = now_boottime_ms;
            let desired_key = format!("platform_profile:{desired:?}");
            let outcome = if self.begin_component_retry(
                "platform_profile",
                &desired_key,
                action,
                &profile.id,
                generation,
                retry_time,
            ) {
                let outcome = apply_profile_component(
                    self,
                    &self.state.automation_write_gate,
                    desired,
                    || {
                        self.automation_operation_preflight(
                            profile,
                            action,
                            sample,
                            generation,
                            "platform_profile",
                        )
                    },
                )
                .await;
                self.finish_component_retry("platform_profile", &outcome);
                outcome
            } else {
                ComponentOutcome {
                    component: "platform_profile",
                    state: if self.component_retry_confirmed("platform_profile") {
                        "unchanged_confirmed"
                    } else {
                        "pending"
                    },
                    detail: if self.component_retry_confirmed("platform_profile") {
                        "previous backend readback confirmed this desired value".into()
                    } else {
                        "waiting for the scheduled retry interval".into()
                    },
                }
            };
            if outcome.state == "confirmed" || outcome.state == "unchanged_confirmed" {
                if let Some(provider) = &self.asusd {
                    if let Ok(actual) = provider.get_profile().await {
                        self.state.control.write().expect("rwlock poisoned").profile = Some(actual);
                    }
                }
            }
            results.push(format_component_outcome(&outcome));
            blocked |= outcome.state == "blocked" || outcome.state == "failed";
        }

        if self.state.automation_generation.load(Ordering::Acquire) != generation
            || !self.read_config().automation.enabled
            || self.read_config().automation.manual_override
        {
            results.push(
                "blocked: remaining operations cancelled because automation state changed".into(),
            );
            return (results, true);
        }
        if let Some(desired) = profile.settings.battery_charge_limit {
            let limit = BatteryLimitPercent(desired);
            let retry_time = now_boottime_ms;
            let desired_key = format!("battery_charge_limit:{}", limit.0);
            let outcome = if self.begin_component_retry(
                "battery_charge_limit",
                &desired_key,
                action,
                &profile.id,
                generation,
                retry_time,
            ) {
                let outcome = apply_battery_limit_component(
                    self,
                    &self.state.automation_write_gate,
                    limit,
                    || {
                        self.automation_operation_preflight(
                            profile,
                            action,
                            sample,
                            generation,
                            "battery_charge_limit",
                        )
                    },
                )
                .await;
                self.finish_component_retry("battery_charge_limit", &outcome);
                outcome
            } else {
                ComponentOutcome {
                    component: "battery_charge_limit",
                    state: if self.component_retry_confirmed("battery_charge_limit") {
                        "unchanged_confirmed"
                    } else {
                        "pending"
                    },
                    detail: if self.component_retry_confirmed("battery_charge_limit") {
                        "previous backend readback confirmed this desired value".into()
                    } else {
                        "waiting for the scheduled retry interval".into()
                    },
                }
            };
            if outcome.state == "confirmed" || outcome.state == "unchanged_confirmed" {
                if let Ok(actual) = self.read_battery_limit().await {
                    self.state
                        .control
                        .write()
                        .expect("rwlock poisoned")
                        .battery_limit = Some(actual);
                }
            }
            results.push(format_component_outcome(&outcome));
            blocked |= outcome.state == "blocked" || outcome.state == "failed";
        }

        for reason in automation_skipped_components(&profile.settings) {
            results.push(reason.into());
            blocked = true;
        }
        if results.is_empty() {
            results.push("blocked: preset has no safely automatable components".into());
            blocked = true;
        }
        (results, blocked)
    }

    fn persist_config(&self, mut config: AppConfig) -> Result<AppConfig, String> {
        let _write_gate = self
            .state
            .automation_write_gate
            .lock()
            .expect("write-intent mutex poisoned");
        config.version = config.version.max(rog_core::CONFIG_VERSION);
        validate_config(&config)?;
        let mut stored = self.state.config.write().expect("rwlock poisoned");
        let path = self.state.config_path.as_ref().ok_or_else(|| {
            "Configuration path is unavailable because HOME and XDG_CONFIG_HOME are not set."
                .to_string()
        })?;
        let invalidate = automation_rules_changed(&stored, &config);
        save_config_atomic(path, &config)?;
        *stored = config.clone();
        if invalidate {
            self.invalidate_automation_runtime(&config.automation);
        }
        Ok(config)
    }

    fn mutate_config<F>(&self, update: F) -> fdo::Result<AppConfig>
    where
        F: FnOnce(&mut AppConfig) -> Result<(), String>,
    {
        let _write_gate = self
            .state
            .automation_write_gate
            .lock()
            .expect("write-intent mutex poisoned");
        let mut stored = self.state.config.write().expect("rwlock poisoned");
        let mut config = stored.clone();
        update(&mut config).map_err(fdo::Error::InvalidArgs)?;
        config.version = config.version.max(rog_core::CONFIG_VERSION);
        validate_config(&config).map_err(fdo::Error::InvalidArgs)?;
        let path = self.state.config_path.as_ref().ok_or_else(|| {
            fdo::Error::Failed(
                "Configuration path is unavailable because HOME and XDG_CONFIG_HOME are not set."
                    .to_string(),
            )
        })?;
        let invalidate = automation_rules_changed(&stored, &config);
        save_config_atomic(path, &config).map_err(fdo::Error::Failed)?;
        *stored = config.clone();
        if invalidate {
            self.invalidate_automation_runtime(&config.automation);
        }
        Ok(config)
    }

    fn set_control_state(
        &self,
        profile: Option<PerformanceProfile>,
        gpu_mode: Option<GpuMode>,
        battery_limit: Option<BatteryLimitPercent>,
    ) {
        let mut guard = self.state.control.write().expect("rwlock poisoned");
        guard.profile = profile;
        guard.gpu_mode = gpu_mode;
        guard.battery_limit = battery_limit;
    }

    fn update_gpu_switch_status(&self, status: &SupergfxSwitchStatus) {
        let mut guard = self.state.inner.write().expect("rwlock poisoned");
        apply_gpu_switch_status_to_caps(&mut guard.caps, status);
    }

    fn update_gpu_backend_error(&self, error: &rog_core::RogError) {
        let mut guard = self.state.inner.write().expect("rwlock poisoned");
        match error {
            rog_core::RogError::PermissionDenied(_) => {
                guard.caps.gpu_external_authorization = "denied_by_supergfxd".to_string();
                guard.caps.gpu_mode_access = FeatureAvailability::new(
                    FeatureAccessState::PermissionDenied,
                    "supergfxd or its system policy denied this mode switch. Authorization belongs to the external service; running ROG Helper as root is not a fallback.",
                );
            }
            rog_core::RogError::DependencyMissing(_)
            | rog_core::RogError::TransientFailure(_)
            | rog_core::RogError::TemporarilyUnavailable(_)
            | rog_core::RogError::Unexpected(_) => {
                guard.caps.gpu_switch_state = GpuSwitchState::Unavailable;
                guard.caps.gpu_switch_hint =
                    "supergfxd could not complete the requested mode switch right now.".to_string();
                guard.caps.gpu_mode_access = FeatureAvailability::new(
                    FeatureAccessState::TemporarilyUnavailable,
                    "supergfxd is present, but the requested GPU mode switch is currently unavailable.",
                );
            }
            rog_core::RogError::NotSupported(_) | rog_core::RogError::InvalidInput(_) => {}
        }
    }

    fn update_fan_control_state(
        &self,
        mode: FanControlMode,
        last_action: impl Into<String>,
        boost_until_ms: Option<u64>,
    ) {
        let last_action = last_action.into();
        let mut guard = self.state.control.write().expect("rwlock poisoned");
        guard.fan_mode = mode;
        guard.fan_last_action = Some(last_action.clone());
        guard.fan_boost_until_ms = boost_until_ms;
        drop(guard);
        let mut state = self.state.inner.write().expect("rwlock poisoned");
        state.fan_state.mode = mode;
        state.fan_state.last_action = Some(last_action);
        state.fan_state.active_boost_until_ms = boost_until_ms;
    }

    fn refresh_cpu_state(&self) -> rog_core::RogResult<()> {
        let (timestamp_ms, temp_c) = {
            let state = self.state.inner.read().expect("rwlock poisoned");
            (state.telemetry.timestamp_ms, state.telemetry.cpu_temp_c)
        };
        let cpu = self.cpu.read_snapshot(timestamp_ms, temp_c)?;
        self.set_cpu_telemetry(cpu);
        Ok(())
    }

    async fn apply_cpu_control(&self, request: CpuControlRequest) -> rog_core::RogResult<()> {
        let result = with_privileged_fallback(
            || self.cpu.apply_control(&request),
            || privileged_client::apply_cpu(&request),
        )
        .await;

        {
            let mut privilege = self.state.cpu_privilege.write().expect("rwlock poisoned");
            match &result {
                Ok(CpuWriteSource::Privileged) => {
                    privilege.authorization = CpuAuthorization::Authorized;
                }
                Err(rog_core::RogError::PermissionDenied(message))
                    if message.contains("authorization") =>
                {
                    privilege.authorization = CpuAuthorization::Denied;
                }
                Err(rog_core::RogError::TemporarilyUnavailable(message))
                    if message.contains("helper") =>
                {
                    privilege.status.privileged_helper_reachable = false;
                    privilege.authorization = CpuAuthorization::Unavailable;
                }
                _ => {}
            }
        }

        let refresh = self.refresh_cpu_state();
        self.set_cpu_caps(self.cpu.probe_caps());
        result?;
        refresh?;
        let state = self.read_state();
        if cpu_request_readback_matches(&request, &state.cpu) == Some(false) {
            return Err(rog_core::RogError::TransientFailure(
                "CPU control readback did not confirm the requested value".to_string(),
            ));
        }
        Ok(())
    }
}

const MISSING_FAN_ROW_RETENTION_MS: u64 = 30_000;

fn retain_recently_missing_fan_rows(previous: &TelemetrySnapshot, current: &mut TelemetrySnapshot) {
    for previous_row in &previous.fan_rows {
        let still_present = current.fan_rows.iter().any(|current_row| {
            (!previous_row.stable_id.is_empty() && current_row.stable_id == previous_row.stable_id)
                || current_row.source == previous_row.source
        });
        let age = current
            .timestamp_ms
            .saturating_sub(previous_row.sampled_at_ms);
        if still_present || age > MISSING_FAN_ROW_RETENTION_MS {
            continue;
        }
        let mut missing = previous_row.clone();
        missing.rpm = None;
        missing.telemetry_available = false;
        missing.freshness = "stale".to_string();
        missing.telemetry_reason = "source_removed".to_string();
        current.fan_rows.push(missing);
    }
    current.fan_rows.sort_by(|left, right| {
        left.stable_id
            .cmp(&right.stable_id)
            .then_with(|| left.source.cmp(&right.source))
    });
}

fn retain_recently_missing_fan_infos(previous: &FanState, current: &mut FanState, now_ms: u64) {
    for previous_fan in &previous.fans {
        let still_present = current
            .fans
            .iter()
            .any(|current_fan| current_fan.id == previous_fan.id);
        let age = now_ms.saturating_sub(previous_fan.sampled_at_ms);
        if still_present || age > MISSING_FAN_ROW_RETENTION_MS {
            continue;
        }
        let mut missing = previous_fan.clone();
        missing.current_rpm = None;
        missing.rpm_readable = false;
        missing.freshness = "stale".to_string();
        missing.telemetry_reason = "source_removed".to_string();
        missing.controllable = false;
        missing.privileged_write = false;
        missing.access_state = "telemetry_unavailable".to_string();
        current.fans.push(missing);
    }
    current.fans.sort_by(|left, right| left.id.cmp(&right.id));
    current.caps = FanCaps::from_fans(&current.fans);
}

#[interface(name = "io.github.roghelper.Daemon1")]
impl RogHelperDaemon {
    /// Read-only identity handshake used by the UI after package upgrades.
    /// Keeping this independent from GetState lets a new UI distinguish an old
    /// but otherwise responsive session process from a healthy installation.
    fn get_daemon_info(&self) -> HashMap<String, OwnedValue> {
        daemon_info_to_dbus()
    }

    fn get_storage_state(&self) -> HashMap<String, OwnedValue> {
        storage_dbus::encode(
            &self.state.storage.read().expect("storage lock poisoned"),
            false,
        )
    }

    fn get_storage_diagnostics(&self) -> HashMap<String, OwnedValue> {
        storage_dbus::encode(
            &self.state.storage.read().expect("storage lock poisoned"),
            true,
        )
    }

    /// Returns a fresh, read-only assessment; no storage action is authorized here.
    async fn plan_storage_operation(&self, request_json: &str) -> fdo::Result<String> {
        if request_json.len() > 4096 {
            return Err(fdo::Error::InvalidArgs(
                "storage request is too large".into(),
            ));
        }
        let request: rog_core::StorageOperationRequest = serde_json::from_str(request_json)
            .map_err(|error| {
                fdo::Error::InvalidArgs(format!("invalid storage request: {error}"))
            })?;
        let plan = rog_providers::storage::preview_storage_operation(&request).await;
        serde_json::to_string(&plan)
            .map_err(|error| fdo::Error::Failed(format!("cannot encode storage plan: {error}")))
    }

    /// Executes only a freshly validated mount or unmount, independent of any preview.
    async fn execute_storage_operation(
        &self,
        request_json: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] session_connection: &Connection,
    ) -> fdo::Result<String> {
        if request_json.len() > 4096 {
            return Err(fdo::Error::InvalidArgs(
                "storage request is too large".into(),
            ));
        }
        let request: rog_core::StorageExecutionRequest = serde_json::from_str(request_json)
            .map_err(|error| {
                fdo::Error::InvalidArgs(format!("invalid storage request: {error}"))
            })?;
        if !matches!(
            request.target.intent,
            rog_core::StorageOperationIntent::Mount | rog_core::StorageOperationIntent::Unmount
        ) {
            return Err(fdo::Error::InvalidArgs(
                "only mount and unmount can execute".into(),
            ));
        }
        if !rog_core::STORAGE_EXECUTION_ENABLED {
            return serde_json::to_string(&rog_core::StorageExecutionResult {
                outcome: rog_core::StorageExecutionOutcome::Failed,
                message: "Mount and unmount execution is disabled until target identity can be guaranteed at backend use".into(),
                mount_points: Vec::new(),
            })
            .map_err(|error| fdo::Error::Failed(format!("cannot encode storage result: {error}")));
        }
        let result = if let Ok(_guard) = self.state.storage_operation_lock.try_lock() {
            if self
                .state
                .storage_operation_uncertain
                .swap(true, Ordering::SeqCst)
            {
                rog_core::StorageExecutionResult {
                    outcome: rog_core::StorageExecutionOutcome::Uncertain,
                    message: "A prior storage operation is unresolved; verify final device state and ensure the backend has stopped before restarting the daemon".into(),
                    mount_points: Vec::new(),
                }
            } else {
                let result =
                    storage_execution::execute(&request.target, &header, session_connection).await;
                if result.outcome != rog_core::StorageExecutionOutcome::Uncertain {
                    self.state
                        .storage_operation_uncertain
                        .store(false, Ordering::SeqCst);
                }
                result
            }
        } else {
            rog_core::StorageExecutionResult {
                outcome: rog_core::StorageExecutionOutcome::Failed,
                message: "Another storage operation is in progress".into(),
                mount_points: Vec::new(),
            }
        };
        serde_json::to_string(&result)
            .map_err(|error| fdo::Error::Failed(format!("cannot encode storage result: {error}")))
    }

    fn get_configuration(&self) -> String {
        config_to_toml(&self.read_config()).unwrap_or_else(|error| {
            warn!("failed to serialize in-memory configuration: {error}");
            config_to_toml(&AppConfig::default()).expect("default configuration serializes")
        })
    }

    fn set_configuration(&self, contents: &str) -> fdo::Result<()> {
        let config = toml::from_str::<AppConfig>(contents).map_err(|error| {
            fdo::Error::InvalidArgs(format!("configuration is invalid: {error}"))
        })?;
        self.mutate_config(move |current| {
            let manual_override = current.automation.manual_override;
            *current = config;
            current.automation.manual_override = manual_override;
            Ok(())
        })
        .map(|_| ())
    }

    fn resume_automation(&self) -> fdo::Result<()> {
        self.mutate_config(|config| {
            config.automation.manual_override = false;
            Ok(())
        })?;
        self.invalidate_power_freshness(FreshnessEvent::ClockResume, "explicit automation resume");
        self.state.policy.write().expect("rwlock poisoned").resume();
        *self.state.automation_retry.lock().expect("mutex poisoned") =
            AutomationRetryRuntime::default();
        let mut status = self
            .state
            .automation_status
            .write()
            .expect("rwlock poisoned");
        status.state = if self.read_config().automation.enabled {
            "monitoring"
        } else {
            "disabled"
        };
        status.source_freshness = "awaiting post-resume physical battery refresh".into();
        status.retry_status = "cancelled; waiting for post-resume refresh".into();
        status.explanation = "Automation resumed by the user; a newly timestamped physical battery sample and fresh dwell are required before evaluation.".into();
        info!(target: "rog_helper::policy", event = "resume", "automatic policy resumed explicitly");
        Ok(())
    }

    /// Explicitly pause automatic policy until the user resumes it.
    fn pause_automation(&self) -> fdo::Result<()> {
        self.mutate_config(|config| {
            config.automation.manual_override = true;
            Ok(())
        })?;
        self.state
            .policy
            .write()
            .expect("rwlock poisoned")
            .set_manual_override(true);
        let mut status = self
            .state
            .automation_status
            .write()
            .expect("rwlock poisoned");
        status.state = "manual_override";
        status.retry_status = "cancelled by manual override".into();
        status.explanation =
            "Automation paused explicitly by the user; resume it from the UI or CLI.".into();
        info!(target: "rog_helper::policy", event = "manual_override", source = "cli", "automatic policy paused explicitly");
        Ok(())
    }

    /// Advertise only profile choices reported by the active asusd provider.
    async fn get_profile_choices(&self) -> fdo::Result<Vec<String>> {
        let Some(asusd) = &self.asusd else {
            return Ok(Vec::new());
        };
        let caps = asusd.probe_caps().await.map_err(|error| {
            fdo::Error::Failed(format!("could not discover ASUS profiles: {error}"))
        })?;
        Ok(caps
            .profile_choices
            .into_iter()
            .map(profile_to_str)
            .map(str::to_string)
            .collect())
    }

    fn reset_configuration(&self) -> fdo::Result<String> {
        let config = self
            .persist_config(AppConfig::default())
            .map_err(fdo::Error::Failed)?;
        config_to_toml(&config).map_err(fdo::Error::Failed)
    }

    fn list_profiles(&self) -> Vec<(String, String)> {
        self.read_config()
            .profiles
            .into_iter()
            .map(|profile| (profile.id, profile.name))
            .collect()
    }

    fn get_profile(&self, id: &str) -> fdo::Result<String> {
        let config = self.read_config();
        let profile = config
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .ok_or_else(|| fdo::Error::Failed("Saved profile was not found.".into()))?;
        rog_core::config::profile_to_toml(profile).map_err(fdo::Error::Failed)
    }

    fn create_profile(&self, name: &str, settings_toml: &str) -> fdo::Result<String> {
        let settings = toml::from_str::<ProfileSettings>(settings_toml).map_err(|error| {
            fdo::Error::InvalidArgs(format!("profile settings are invalid: {error}"))
        })?;
        let id = new_profile_id();
        let profile = NamedProfile {
            schema_version: rog_core::PROFILE_SCHEMA_VERSION,
            id: id.clone(),
            name: name.trim().to_string(),
            settings,
            future_fields: Default::default(),
        };
        self.mutate_config(|config| rog_core::insert_profile(config, profile))?;
        Ok(id)
    }

    fn update_profile(&self, id: &str, profile_toml: &str) -> fdo::Result<()> {
        let profile = toml::from_str::<NamedProfile>(profile_toml).map_err(|error| {
            fdo::Error::InvalidArgs(format!("saved profile is invalid: {error}"))
        })?;
        if profile.id != id {
            return Err(fdo::Error::InvalidArgs(
                "profile ID cannot be changed by an update".into(),
            ));
        }
        self.mutate_config(|config| rog_core::replace_profile(config, profile))
            .map(|_| ())
    }

    fn delete_profile(&self, id: &str) -> fdo::Result<()> {
        self.mutate_config(|config| rog_core::remove_profile(config, id))
            .map(|_| ())
    }

    fn get_caps(&self) -> HashMap<String, OwnedValue> {
        let state = self.read_state();
        let lighting = self.lighting_diagnostics(None, None);
        caps_with_control_matrix_to_dbus(&state, Some(&lighting))
    }

    async fn get_state(&self) -> HashMap<String, OwnedValue> {
        let state = self.read_state();
        let mut m = state_to_dbus(&state);
        m.insert(
            dbus_keys::state::CPU_CAPS.to_string(),
            ov(cpu_caps_to_dbus(&state.cpu_caps)),
        );
        m.insert(
            dbus_keys::state::CPU.to_string(),
            ov(cpu_to_dbus(&state.cpu)),
        );
        m.insert(
            dbus_keys::FAN_STATE_KEY.to_string(),
            ov(fan_state_to_dbus(&state.fan_state)),
        );
        m.insert(
            dbus_keys::FAN_CAPS_KEY.to_string(),
            ov(fan_caps_to_dbus(&state.fan_state.caps)),
        );
        if let Some(l) = self.lighting_to_dbus().await {
            m.insert(dbus_keys::state::LIGHTING.to_string(), ov(l));
        }
        let lighting_diagnostics = self.lighting_diagnostics(None, None);
        m.insert(
            dbus_keys::state::CAPS.to_string(),
            ov(caps_with_control_matrix_to_dbus(
                &state,
                Some(&lighting_diagnostics),
            )),
        );
        m.insert(
            dbus_keys::state::LIGHTING_DIAGNOSTICS_SUMMARY.to_string(),
            ov(lighting_diagnostics.summary_line()),
        );
        m.insert(
            dbus_keys::state::LIGHTING_DIAGNOSTICS_DETAILS.to_string(),
            ov(lighting_diagnostics.to_report_text()),
        );
        let control = self.read_control_state();
        m.insert(
            dbus_keys::state::AUTOMATION.to_string(),
            ov(automation_status_to_dbus(&self.state)),
        );
        if let Some(p) = control.profile {
            m.insert(dbus_keys::state::PROFILE.to_string(), ov(profile_to_str(p)));
        }
        if let Some(g) = control.gpu_mode {
            m.insert(
                dbus_keys::state::GPU_MODE.to_string(),
                ov(gpu_mode_to_str(g)),
            );
        }
        if let Some(lim) = control.battery_limit {
            m.insert(
                dbus_keys::state::BATTERY_LIMIT.to_string(),
                OwnedValue::from(lim.0 as u64),
            );
        }
        m
    }

    fn get_telemetry(&self) -> HashMap<String, OwnedValue> {
        telemetry_to_dbus(&self.read_state().telemetry)
    }

    fn get_cpu_caps(&self) -> HashMap<String, OwnedValue> {
        cpu_caps_to_dbus(&self.read_state().cpu_caps)
    }

    fn get_cpu_telemetry(&self) -> HashMap<String, OwnedValue> {
        cpu_to_dbus(&self.read_state().cpu)
    }

    fn get_cpu_diagnostics(&self) -> String {
        let state = self.read_state();
        cpu_diagnostics_text(&state.cpu_caps, &state.cpu)
    }

    async fn get_setup_status(&self) -> HashMap<String, OwnedValue> {
        let state = self.read_state();
        let keyboard_paths = self
            .kbd_backlight
            .as_ref()
            .map(|kbd| vec![kbd.brightness_path().display().to_string()])
            .unwrap_or_default();
        let setup = probe_setup_status(
            RogHelperdProbe::AssumeConnected,
            &state.caps,
            &state.cpu_caps,
            &state.fan_state.caps,
            keyboard_paths,
        )
        .await;
        setup_status_to_dbus(&setup)
    }

    async fn get_setup_assistant_snapshot(&self) -> String {
        let state = self.read_state();
        let keyboard_paths = self
            .kbd_backlight
            .as_ref()
            .map(|kbd| vec![kbd.brightness_path().display().to_string()])
            .unwrap_or_default();
        let setup = probe_setup_status(
            RogHelperdProbe::AssumeConnected,
            &state.caps,
            &state.cpu_caps,
            &state.fan_state.caps,
            keyboard_paths,
        )
        .await;
        let system = rog_providers::setup_assistant::inspect_setup_system();
        let plan = rog_providers::setup_assistant::plan_setup(&system, &setup);
        toml::to_string(&rog_core::SetupSnapshot { system, plan }).unwrap_or_default()
    }

    async fn get_privileged_status(&self) -> HashMap<String, OwnedValue> {
        privileged_status_to_dbus(&self.refresh_privileged_status().await)
    }

    fn get_fan_caps(&self) -> HashMap<String, OwnedValue> {
        fan_caps_to_dbus(&self.read_state().fan_state.caps)
    }

    fn get_fan_state(&self) -> HashMap<String, OwnedValue> {
        fan_state_to_dbus(&self.read_state().fan_state)
    }

    fn get_fan_curves(&self) -> HashMap<String, OwnedValue> {
        let mut m = HashMap::new();
        let state = self.read_state();
        let curves = state
            .fan_state
            .fans
            .iter()
            .filter_map(|fan| {
                fan.curve_readback.as_ref().map(|readback| {
                    let mut row = fan_curve_readback_to_dbus(readback);
                    row.insert(
                        dbus_keys::fan_curves::FAN_ID.to_string(),
                        ov(fan.id.clone()),
                    );
                    row
                })
            })
            .collect::<Vec<_>>();
        m.insert(
            dbus_keys::fan_curves::SUPPORTED.to_string(),
            OwnedValue::from(state.fan_state.caps.has_fan_curves),
        );
        m.insert(dbus_keys::fan_curves::CURVES.to_string(), ov(curves));
        m.insert(
            dbus_keys::fan_curves::REASON.to_string(),
            ov(if state.fan_state.caps.has_fan_curves {
                "Current curves are read directly from verified ASUS WMI attributes; reading does not authorize or write hardware."
            } else {
                "No verified readable fan-curve backend is active."
            }
            .to_string()),
        );
        m
    }

    async fn set_fan_auto(&self, fan_id: &str) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let target = (!fan_id.trim().is_empty()).then_some(fan_id);
        let result = privileged_client::set_fan_auto(fan_id)
            .await
            .map_err(map_privileged_fan_error);
        if let Err(rog_core::RogError::PermissionDenied(_)) = &result {
            *self
                .state
                .fan_authorization
                .write()
                .expect("rwlock poisoned") = "denied".to_string();
        }
        if let Ok(state) = self.hwmon.fan_state() {
            self.set_fan_state(state);
        }
        result.map_err(map_rog_error_to_fdo)?;
        let remaining_owned = {
            let mut control = self.state.control.write().expect("rwlock poisoned");
            if let Some(fan_id) = target.filter(|fan_id| !fan_id.trim().is_empty()) {
                control
                    .fan_curve_owned_fan_ids
                    .retain(|owned| owned != fan_id);
            } else {
                control.fan_curve_owned_fan_ids.clear();
            }
            control.fan_curve_owned_fan_ids.clone()
        };
        let next_mode = if remaining_owned.is_empty() {
            FanControlMode::Auto
        } else {
            FanControlMode::Curve
        };
        self.update_fan_control_state(
            next_mode,
            if next_mode == FanControlMode::Auto {
                "Auto request completed. Driver-reported state is not independent firmware confirmation."
            } else {
                "Auto request completed for the selected channel; another daemon-owned curve remains active."
            },
            None,
        );
        Ok(())
    }

    async fn set_fan_manual_percent(&self, fan_id: &str, percent: u64) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let percent = u8::try_from(percent)
            .map_err(|_| fdo::Error::InvalidArgs("fan percent must fit into u8".to_string()))?;
        let target = if self.read_control_state().fan_sync_enabled || fan_id.trim().is_empty() {
            ""
        } else {
            fan_id
        };
        self.hwmon
            .set_fan_manual_percent(target, percent)
            .map_err(map_rog_error_to_fdo)?;
        self.update_fan_control_state(
            FanControlMode::ManualPercent,
            format!("Applied manual fan speed: {percent}%."),
            None,
        );
        self.set_fan_state(self.hwmon.fan_state().map_err(map_rog_error_to_fdo)?);
        Ok(())
    }

    async fn set_fan_rpm_target(&self, fan_id: &str, rpm: u64) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let rpm = u32::try_from(rpm)
            .map_err(|_| fdo::Error::InvalidArgs("fan RPM target must fit into u32".to_string()))?;
        self.hwmon
            .set_fan_rpm_target(fan_id, rpm)
            .map_err(map_rog_error_to_fdo)?;
        self.update_fan_control_state(
            FanControlMode::ManualRpmTarget,
            format!("Applied fan RPM target: {rpm} rpm."),
            None,
        );
        self.set_fan_state(self.hwmon.fan_state().map_err(map_rog_error_to_fdo)?);
        Ok(())
    }

    async fn set_fan_curve(
        &self,
        fan_id: &str,
        curve: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let curve = fan_curve_from_dbus(fan_id, &curve).map_err(map_rog_error_to_fdo)?;
        let result =
            with_fan_curve_recovery(|| privileged_client::set_fan_curve(fan_id, &curve)).await;
        match &result {
            Ok(CpuWriteSource::Privileged) => {
                *self
                    .state
                    .fan_authorization
                    .write()
                    .expect("rwlock poisoned") = "authorized".to_string();
            }
            Err(rog_core::RogError::PermissionDenied(_)) => {
                *self
                    .state
                    .fan_authorization
                    .write()
                    .expect("rwlock poisoned") = "denied".to_string();
            }
            _ => {}
        }
        if let Ok(state) = self.hwmon.fan_state() {
            self.set_fan_state(state);
        }
        result.map_err(map_rog_error_to_fdo)?;
        {
            let mut control = self.state.control.write().expect("rwlock poisoned");
            if !control
                .fan_curve_owned_fan_ids
                .iter()
                .any(|owned| owned == fan_id)
            {
                control.fan_curve_owned_fan_ids.push(fan_id.to_string());
            }
        }
        self.update_fan_control_state(FanControlMode::Curve, "Applied fan curve.", None);
        Ok(())
    }

    fn set_fan_sync(&self, enabled: bool) {
        self.pause_automation_for_manual_action();
        let mut guard = self.state.control.write().expect("rwlock poisoned");
        guard.fan_sync_enabled = enabled;
        guard.fan_last_action = Some(if enabled {
            "Fan sync enabled.".to_string()
        } else {
            "Fan sync disabled.".to_string()
        });
    }

    async fn set_fan_boost(
        &self,
        fan_id: &str,
        percent: u64,
        duration_seconds: u64,
    ) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        if duration_seconds == 0 || duration_seconds > 60 * 60 {
            return Err(fdo::Error::InvalidArgs(
                "fan boost duration must be 1..=3600 seconds".to_string(),
            ));
        }
        let percent = u8::try_from(percent)
            .map_err(|_| fdo::Error::InvalidArgs("fan percent must fit into u8".to_string()))?;
        let target = if fan_id.trim().is_empty() { "" } else { fan_id };
        self.hwmon
            .set_fan_manual_percent(target, percent)
            .map_err(map_rog_error_to_fdo)?;
        let boost_until = now_ms().saturating_add(duration_seconds.saturating_mul(1000));
        self.update_fan_control_state(
            FanControlMode::FullSpeedBoost,
            format!("Fan boost active at {percent}% for {duration_seconds}s."),
            Some(boost_until),
        );
        self.set_fan_state(self.hwmon.fan_state().map_err(map_rog_error_to_fdo)?);

        let daemon = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(duration_seconds)).await;
            let current_until = daemon.read_control_state().fan_boost_until_ms;
            if current_until == Some(boost_until) {
                if let Err(err) = restore_fans_without_prompt().await {
                    warn!("fan boost auto restore failed: {err}");
                    daemon.update_fan_control_state(
                        FanControlMode::ReadOnly,
                        format!("Fan boost restore failed: {err}"),
                        None,
                    );
                } else {
                    daemon.update_fan_control_state(
                        FanControlMode::Auto,
                        "Fan boost finished; restored Auto/BIOS mode.",
                        None,
                    );
                }
                if let Ok(state) = daemon.hwmon.fan_state() {
                    daemon.set_fan_state(state);
                }
            }
        });
        Ok(())
    }

    async fn reset_fans_to_auto(&self) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let result = privileged_client::reset_fans_to_auto()
            .await
            .map_err(map_privileged_fan_error);
        if let Err(rog_core::RogError::PermissionDenied(_)) = &result {
            *self
                .state
                .fan_authorization
                .write()
                .expect("rwlock poisoned") = "denied".to_string();
        }
        if let Ok(state) = self.hwmon.fan_state() {
            self.set_fan_state(state);
        }
        result.map_err(map_rog_error_to_fdo)?;
        self.state
            .control
            .write()
            .expect("rwlock poisoned")
            .fan_curve_owned_fan_ids
            .clear();
        self.update_fan_control_state(
            FanControlMode::Auto,
            "Auto request completed. Driver-reported state is not independent firmware confirmation.",
            None,
        );
        Ok(())
    }

    async fn set_lighting(&self, state: HashMap<String, OwnedValue>) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        const ACCEPTED_KEYS: &[&str] = &[
            "brightness",
            "mode",
            "rgb_hex",
            "secondary_rgb_hex",
            "speed",
            "direction",
            "zone",
        ];
        if let Some(key) = state
            .keys()
            .find(|key| !ACCEPTED_KEYS.contains(&key.as_str()))
        {
            return Err(fdo::Error::InvalidArgs(format!(
                "unknown lighting key '{key}'"
            )));
        }

        let mode = state
            .get("mode")
            .map(|v| {
                <&str>::try_from(v)
                    .map(str::trim)
                    .map(str::to_string)
                    .map_err(|_| {
                        fdo::Error::InvalidArgs("lighting mode must be a string".to_string())
                    })
            })
            .transpose()?;
        if mode.as_deref() == Some("") {
            return Err(fdo::Error::InvalidArgs(
                "lighting mode cannot be empty".to_string(),
            ));
        }
        let rgb_hex = state
            .get("rgb_hex")
            .map(|v| {
                <&str>::try_from(v)
                    .map_err(|_| fdo::Error::InvalidArgs("rgb_hex must be a string".to_string()))
            })
            .transpose()?;
        let rgb = rgb_hex
            .map(RgbColor::parse_hex)
            .transpose()
            .map_err(map_rog_error_to_fdo)?;
        let secondary_rgb = optional_lighting_string(&state, "secondary_rgb_hex")?
            .map(|value| RgbColor::parse_hex(&value))
            .transpose()
            .map_err(map_rog_error_to_fdo)?;
        let speed = optional_lighting_string(&state, "speed")?
            .map(|value| LightingSpeed::from_backend_label(&value));
        let direction = optional_lighting_string(&state, "direction")?
            .map(|value| LightingDirection::from_backend_label(&value));
        let zone = optional_lighting_string(&state, "zone")?;
        let brightness = u64_from_map(&state, "brightness");
        if state.contains_key("brightness") && brightness.is_none() {
            return Err(fdo::Error::InvalidArgs(
                "brightness must be a non-negative integer".to_string(),
            ));
        }
        let brightness = brightness
            .map(|value| {
                u32::try_from(value).map_err(|_| {
                    fdo::Error::InvalidArgs(format!(
                        "lighting brightness {value} exceeds the supported integer range"
                    ))
                })
            })
            .transpose()?;

        if mode.is_none()
            && rgb.is_none()
            && secondary_rgb.is_none()
            && speed.is_none()
            && direction.is_none()
            && zone.is_none()
            && brightness.is_none()
        {
            return Err(fdo::Error::InvalidArgs(
                "lighting request contains no control value".to_string(),
            ));
        }

        if let Some(aura) = &self.aura {
            if let Some(mode) = mode.as_deref() {
                if !aura.can_set_mode() {
                    return Err(fdo::Error::NotSupported(format!(
                        "Aura backend does not expose writable lighting modes for '{mode}'."
                    )));
                }
            }
            if rgb.is_some() && !aura.supports_rgb() {
                return Err(fdo::Error::NotSupported(
                    "RGB colour is not exposed as a writable asusd Aura control.".to_string(),
                ));
            }
            if (secondary_rgb.is_some() || speed.is_some() || direction.is_some() || zone.is_some())
                && !aura.supports_rgb()
            {
                return Err(fdo::Error::NotSupported(
                    "The active asusd Aura contract does not expose structured effects."
                        .to_string(),
                ));
            }
            if !aura.can_set_brightness() {
                if let (Some(brightness), Some(kbd)) = (brightness, self.kbd_backlight.as_ref()) {
                    if brightness > kbd.max_brightness() {
                        return Err(fdo::Error::InvalidArgs(format!(
                            "keyboard brightness {brightness} exceeds backend maximum {}",
                            kbd.max_brightness()
                        )));
                    }
                } else if brightness.is_some() {
                    return Err(fdo::Error::NotSupported(
                        "Aura backend does not expose brightness and no sysfs keyboard backlight fallback is available."
                            .to_string(),
                    ));
                }
            }
            let has_effect_fields = mode.is_some()
                || rgb.is_some()
                || secondary_rgb.is_some()
                || speed.is_some()
                || direction.is_some()
                || zone.is_some();
            if has_effect_fields {
                let mut effect = aura.read_effect().await.map_err(map_rog_error_to_fdo)?;
                if let Some(mode) = mode.as_deref() {
                    effect.mode = LightingMode::parse_label(mode)
                        .unwrap_or_else(|| LightingMode::Other(mode.trim().to_string()));
                }
                if let Some(rgb) = rgb {
                    effect.primary = rgb;
                }
                if let Some(rgb) = secondary_rgb {
                    effect.secondary = rgb;
                }
                if let Some(speed) = speed.as_ref() {
                    effect.speed = asusd_speed(speed)?;
                }
                if let Some(direction) = direction.as_ref() {
                    effect.direction = asusd_direction(direction)?;
                }
                if let Some(zone) = zone.as_deref() {
                    effect.zone = asusd_zone(zone)?;
                }
                aura.set_effect(effect)
                    .await
                    .map_err(map_rog_error_to_fdo)?;
            }

            if let Some(brightness) = brightness {
                if aura.can_set_brightness() {
                    aura.set_brightness(brightness)
                        .await
                        .map_err(map_rog_error_to_fdo)?;
                } else if let Some(kbd) = &self.kbd_backlight {
                    self.set_sysfs_keyboard_brightness(kbd, brightness)
                        .await
                        .map_err(map_rog_error_to_fdo)?;
                }
            }

            self.record_lighting_outcome(if has_effect_fields {
                LightingApplyOutcome::AcceptedNoReadback
            } else {
                LightingApplyOutcome::Verified
            });

            return Ok(());
        }

        if self.native_aura_hid_supported() {
            if zone.is_some() {
                return Err(fdo::Error::NotSupported(
                    "This verified G615JM Aura backend is single-target RGB and exposes no basic zones."
                        .to_string(),
                ));
            }
            let has_effect_fields = mode.is_some()
                || rgb.is_some()
                || secondary_rgb.is_some()
                || speed.is_some()
                || direction.is_some();
            if has_effect_fields {
                require_native_aura_rgb_write_policy()?;
                let previous = self
                    .state
                    .native_lighting
                    .read()
                    .expect("rwlock poisoned")
                    .request
                    .clone();
                let requested_mode = mode
                    .as_deref()
                    .map(LightingMode::from_backend_label)
                    .or_else(|| previous.as_ref().map(|request| request.mode.clone()))
                    .unwrap_or(LightingMode::Static);
                let caps = g615jm_lighting_caps();
                let supports = |modes: &[LightingMode]| {
                    modes
                        .iter()
                        .any(|candidate| candidate.same_user_mode(&requested_mode))
                };
                let request = LightingApplyRequest {
                    primary_rgb: supports(&caps.modes_requiring_primary_rgb)
                        .then(|| {
                            rgb.or_else(|| {
                                previous.as_ref().and_then(|request| request.primary_rgb)
                            })
                        })
                        .flatten(),
                    secondary_rgb: supports(&caps.modes_supporting_secondary_rgb)
                        .then(|| {
                            secondary_rgb.or_else(|| {
                                previous.as_ref().and_then(|request| request.secondary_rgb)
                            })
                        })
                        .flatten(),
                    brightness: None,
                    speed: supports(&caps.modes_supporting_speed)
                        .then(|| {
                            speed.or_else(|| {
                                previous.as_ref().and_then(|request| request.speed.clone())
                            })
                        })
                        .flatten(),
                    direction: supports(&caps.modes_supporting_direction)
                        .then(|| {
                            direction.or_else(|| {
                                previous
                                    .as_ref()
                                    .and_then(|request| request.direction.clone())
                            })
                        })
                        .flatten(),
                    zone: None,
                    apply_to_all: false,
                    mode: requested_mode,
                };
                request
                    .validate_against(&caps)
                    .map_err(map_rog_error_to_fdo)?;
                let applied = match privileged_client::set_aura_effect(&request).await {
                    Ok(applied) => applied,
                    Err(error) => {
                        let authorization = match error.code {
                            rog_core::PrivilegedErrorCode::NotAuthorized => "denied",
                            rog_core::PrivilegedErrorCode::HardwareUnavailable
                            | rog_core::PrivilegedErrorCode::PermissionDenied
                            | rog_core::PrivilegedErrorCode::BackendFailure
                            | rog_core::PrivilegedErrorCode::Unexpected => "unavailable",
                            rog_core::PrivilegedErrorCode::NotSupported
                            | rog_core::PrivilegedErrorCode::InvalidInput => "not_checked",
                        };
                        *self
                            .state
                            .lighting_authorization
                            .write()
                            .expect("rwlock poisoned") = authorization.to_string();
                        self.state
                            .native_lighting
                            .write()
                            .expect("rwlock poisoned")
                            .outcome = Some(LightingApplyOutcome::Failed(error.message.clone()));
                        return Err(map_rog_error_to_fdo(map_privileged_lighting_error(error)));
                    }
                };
                let mut runtime = self.state.native_lighting.write().expect("rwlock poisoned");
                runtime.request = Some(request);
                drop(runtime);
                *self
                    .state
                    .lighting_authorization
                    .write()
                    .expect("rwlock poisoned") = "authorized".to_string();
                if !applied {
                    info!("suppressed duplicate native Aura effect request");
                }
            }
            if let Some(brightness) = brightness {
                let Some(kbd) = &self.kbd_backlight else {
                    return Err(fdo::Error::NotSupported(
                        "Native Aura RGB is available, but no keyboard brightness endpoint was found."
                            .to_string(),
                    ));
                };
                if let Err(error) = self.set_sysfs_keyboard_brightness(kbd, brightness).await {
                    self.record_lighting_outcome(LightingApplyOutcome::Failed(error.to_string()));
                    return Err(map_rog_error_to_fdo(error));
                }
            }
            self.record_lighting_outcome(if has_effect_fields {
                LightingApplyOutcome::AcceptedNoReadback
            } else {
                LightingApplyOutcome::Verified
            });
            return Ok(());
        }

        if rgb.is_some()
            || secondary_rgb.is_some()
            || speed.is_some()
            || direction.is_some()
            || zone.is_some()
        {
            return Err(fdo::Error::NotSupported(
                "RGB/effect controls require ASUS Aura support. Current backend only supports keyboard brightness."
                    .to_string(),
            ));
        }
        let mode = mode.unwrap_or_else(|| "Static".to_string());
        if mode.eq_ignore_ascii_case("off") {
            // Off is the only synthetic mode supported by the brightness-only
            // sysfs backend, and maps exactly to brightness zero.
        } else if !mode.eq_ignore_ascii_case("static") {
            return Err(fdo::Error::NotSupported(format!(
                "Lighting mode '{mode}' is not supported by the sysfs LED backend."
            )));
        }

        let Some(kbd) = &self.kbd_backlight else {
            return Err(fdo::Error::NotSupported(
                "lighting not supported on this system".to_string(),
            ));
        };

        let brightness = if mode.eq_ignore_ascii_case("off") {
            0
        } else {
            match brightness {
                Some(brightness) => brightness,
                None => kbd.read_brightness().map_err(map_rog_error_to_fdo)?,
            }
        };
        self.set_sysfs_keyboard_brightness(kbd, brightness)
            .await
            .map_err(map_rog_error_to_fdo)?;
        self.record_lighting_outcome(LightingApplyOutcome::Verified);
        Ok(())
    }

    async fn set_profile(&self, profile: &str) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let Some(asusd) = &self.asusd else {
            return Err(fdo::Error::NotSupported(
                "profile control requires asusd platform interface".to_string(),
            ));
        };

        let profile = parse_profile_request(profile).map_err(fdo::Error::InvalidArgs)?;
        asusd
            .set_profile(profile.clone())
            .await
            .map_err(map_rog_error_to_fdo)?;

        let readback = asusd.get_profile().await;
        let mut guard = self.state.control.write().expect("rwlock poisoned");
        confirm_profile_readback(&mut guard.profile, &profile, readback)
            .map_err(map_rog_error_to_fdo)
    }

    async fn set_gpu_mode(&self, mode: &str) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let Some(supergfx) = &self.supergfx else {
            return Err(fdo::Error::NotSupported(
                "GPU mode control requires supergfxd".to_string(),
            ));
        };

        let status = match supergfx.switch_status().await {
            Ok(status) => status,
            Err(error) => {
                self.update_gpu_backend_error(&error);
                return Err(map_rog_error_to_fdo(error));
            }
        };
        self.update_gpu_switch_status(&status);
        if status.state.blocks_new_switch() {
            return Err(fdo::Error::Failed(status.hint));
        }

        let mode = parse_gpu_mode_request(mode).map_err(fdo::Error::InvalidArgs)?;
        if let Err(error) = supergfx.set_mode(mode).await {
            self.update_gpu_backend_error(&error);
            return Err(map_rog_error_to_fdo(error));
        }

        if let Ok(confirmed) = supergfx.get_mode().await {
            let mut guard = self.state.control.write().expect("rwlock poisoned");
            guard.gpu_mode = Some(confirmed);
        }
        if let Ok(status) = supergfx.switch_status().await {
            self.update_gpu_switch_status(&status);
        }
        Ok(())
    }

    async fn set_battery_limit(&self, limit: u64) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let limit = u8::try_from(limit)
            .map_err(|_| fdo::Error::InvalidArgs("battery limit must fit into u8".to_string()))?;
        let limit = BatteryLimitPercent(limit)
            .validate_control()
            .map_err(map_rog_error_to_fdo)?;
        let backend = self.read_state().caps.battery_limit_backend;
        let confirmed = if backend == "asusd" {
            let asusd = self.asusd.as_ref().ok_or_else(|| {
                fdo::Error::NotSupported("battery limit requires asusd".to_string())
            })?;
            asusd.set_limit(limit).await.map_err(map_rog_error_to_fdo)?;
            asusd.get_limit().await.map_err(map_rog_error_to_fdo)?
        } else if backend == "power_supply_sysfs" {
            let control = self.battery_charge_limit.as_ref().ok_or_else(|| {
                fdo::Error::NotSupported(
                    "standard battery charge-limit endpoint is unavailable".to_string(),
                )
            })?;
            match control.set_limit(limit) {
                Ok(actual) => actual,
                Err(rog_core::RogError::PermissionDenied(_)) => {
                    match privileged_client::set_battery_charge_limit(limit.0).await {
                        Ok(actual) => {
                            self.update_battery_authorization("authorized");
                            BatteryLimitPercent(actual)
                        }
                        Err(error) => {
                            let mapped = map_privileged_battery_error(error);
                            let authorization = match &mapped {
                                rog_core::RogError::PermissionDenied(_) => "denied",
                                rog_core::RogError::TemporarilyUnavailable(_) => "unavailable",
                                _ => "required",
                            };
                            self.update_battery_authorization(authorization);
                            return Err(map_rog_error_to_fdo(mapped));
                        }
                    }
                }
                Err(error) => return Err(map_rog_error_to_fdo(error)),
            }
        } else {
            return Err(fdo::Error::NotSupported(
                "battery charge-limit control is unsupported".to_string(),
            ));
        };
        let mut guard = self.state.control.write().expect("rwlock poisoned");
        guard.battery_limit = Some(confirmed);
        Ok(())
    }

    async fn set_cpu_turbo(&self, enabled: bool) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        self.apply_cpu_control(CpuControlRequest::Turbo(enabled))
            .await
            .map_err(map_rog_error_to_fdo)
    }

    async fn set_cpu_power_mode(&self, mode: &str) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let mode = CpuPowerMode::parse(mode).map_err(map_rog_error_to_fdo)?;
        self.apply_cpu_control(CpuControlRequest::PowerMode(mode))
            .await
            .map_err(map_rog_error_to_fdo)
    }

    async fn set_cpu_governor(&self, governor: &str) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        self.apply_cpu_control(CpuControlRequest::Governor(governor.to_string()))
            .await
            .map_err(map_rog_error_to_fdo)
    }

    async fn set_cpu_epp(&self, epp: &str) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        self.apply_cpu_control(CpuControlRequest::Epp(epp.to_string()))
            .await
            .map_err(map_rog_error_to_fdo)
    }

    async fn set_cpu_freq_limits(&self, min_mhz: u64, max_mhz: u64) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let min = if min_mhz == 0 {
            None
        } else {
            Some(u32::try_from(min_mhz).map_err(|_| {
                fdo::Error::InvalidArgs("min_mhz does not fit into u32".to_string())
            })?)
        };
        let max = if max_mhz == 0 {
            None
        } else {
            Some(u32::try_from(max_mhz).map_err(|_| {
                fdo::Error::InvalidArgs("max_mhz does not fit into u32".to_string())
            })?)
        };

        self.apply_cpu_control(CpuControlRequest::FrequencyLimits {
            min_mhz: min,
            max_mhz: max,
        })
        .await
        .map_err(map_rog_error_to_fdo)
    }

    async fn set_cpu_core_online(&self, core_id: u64, online: bool) -> fdo::Result<()> {
        self.pause_automation_for_manual_action();
        let _control_guard = self.state.hardware_control_lock.lock().await;
        let core_id = u32::try_from(core_id).map_err(|_| {
            fdo::Error::InvalidArgs("logical CPU id does not fit into u32".to_string())
        })?;
        self.apply_cpu_control(CpuControlRequest::CoreOnline { core_id, online })
            .await
            .map_err(map_rog_error_to_fdo)
    }
}

fn same_raw_topology(
    previous: &[rog_core::StorageTopology],
    current: &[rog_core::StorageTopology],
) -> bool {
    previous.len() == current.len()
        && previous.iter().zip(current).all(|(old, new)| {
            old.namespace == new.namespace
                && old.capacity_bytes == new.capacity_bytes
                && old.logical_block_size == new.logical_block_size
                && old.physical_block_size == new.physical_block_size
                && old.read_only == new.read_only
                && old.removable == new.removable
                && old.protection == new.protection
                && old.partitions.len() == new.partitions.len()
                && old.partitions.iter().zip(&new.partitions).all(|(a, b)| {
                    a.id == b.id
                        && a.number == b.number
                        && a.start_bytes == b.start_bytes
                        && a.length_bytes == b.length_bytes
                        && a.mount_points == b.mount_points
                        && a.protection == b.protection
                        && a.filesystem == b.filesystem
                        && a.label == b.label
                })
        })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let effective_uid = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|uids| uids.split_whitespace().nth(1))
        .and_then(|uid| uid.parse::<u32>().ok());
    if effective_uid.is_none_or(|uid| uid == 0) {
        anyhow::bail!(
            "Run rog-helperd as your desktop user. Hardware authorization is handled separately."
        );
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,rog_helper=debug".into()),
        )
        .with_target(false)
        .init();

    info!("starting rog-helperd");

    let resolved_config_path = config_path();
    let (app_config, app_config_path) = match resolved_config_path {
        Ok(path) => {
            let legacy = legacy_ui_config_path().unwrap_or_else(|_| path.with_file_name("ui.toml"));
            let loaded = load_or_migrate(&path, &legacy);
            for warning in &loaded.warnings {
                warn!("{warning}");
            }
            info!("configuration path: {}", path.display());
            (loaded.config, Some(path))
        }
        Err(error) => {
            warn!("{error}; using in-memory defaults");
            (AppConfig::default(), None)
        }
    };

    let (mut upower, mut upower_retry, upower_startup_error) =
        initialize_optional_provider(Instant::now(), UPowerProvider::connect_system).await;
    if let Some(error) = upower_startup_error {
        warn!("UPower unavailable at startup; retrying: {error}");
    }
    let hwmon = HwmonTelemetryProvider::default();
    let mut thermal_sensors = rog_providers::thermal_sensors::ThermalSensorProvider::default();
    let cpu = CpuTelemetryProvider::default();
    let nvidia = NvidiaSmiTelemetryProvider::default();
    let memory = MemoryTelemetryProvider::default();
    let power_supply = PowerSupplySysfsProvider::default();
    let (battery_charge_limit, battery_charge_limit_probe_error) =
        match power_supply.charge_limit_control() {
            Ok(control) => (control, None),
            Err(error) => (None, Some(error.to_string())),
        };
    let (kbd_backlight, kbd_backlight_probe_error) = match KbdBacklightSysfs::probe() {
        Ok(v) => (v, None),
        Err(e) => {
            warn!("kbd backlight probe failed: {e}");
            (None, Some(e.to_string()))
        }
    };
    let (asusd, asusd_connect_error) = match AsusdPlatformProvider::connect_system().await {
        Ok(v) => (v, None),
        Err(e) => {
            warn!("asusd platform provider probe failed: {e}");
            (None, Some(e.to_string()))
        }
    };
    let (aura, aura_probe_diagnostics, aura_probe_notes, aura_probe_error) =
        match AuraProvider::probe_system().await {
            Ok(probe) => (probe.provider, probe.diagnostics, probe.notes, None),
            Err(e) => {
                warn!("asusd Aura provider probe failed: {e}");
                let mut diagnostics = AuraProbeDiagnostics::default();
                diagnostics.probe_errors.push(e.to_string());
                (
                    None,
                    diagnostics,
                    vec!["asusd Aura probe could not run to completion.".to_string()],
                    Some(e.to_string()),
                )
            }
        };
    let native_aura_hid = scan_native_aura_hid();
    let native_aura_identity_supported = native_aura_hid
        .devices
        .iter()
        .any(|device| device.protocol.is_some());
    let native_aura_supported =
        native_aura_identity_supported && !aura_probe_diagnostics.service_detected;
    let (supergfx, supergfx_connect_error) = match SupergfxProvider::connect_system().await {
        Ok(v) => (v, None),
        Err(e) => {
            warn!("supergfx provider probe failed: {e}");
            (None, Some(e.to_string()))
        }
    };

    let mut caps = DeviceCaps::unknown();
    let hw_snapshot = hwmon.read_snapshot().unwrap_or_else(|e| {
        warn!("hwmon read failed: {e}");
        TelemetrySnapshot::empty_now(now_ms())
    });
    let cpu_caps = cpu.probe_caps();
    let initial_cpu = cpu
        .read_snapshot(now_ms(), hw_snapshot.cpu_temp_c)
        .unwrap_or_else(|e| {
            warn!("cpu telemetry read failed: {e}");
            CpuTelemetry::empty_now(now_ms())
        });
    let initial_fan_state = hwmon.fan_state().unwrap_or_else(|e| {
        warn!("fan capability probe failed: {e}");
        FanState::from_fans(
            hw_snapshot
                .fan_rows
                .iter()
                .enumerate()
                .map(|(idx, fan)| FanInfo::read_only_from_telemetry((idx + 1) as u32, fan))
                .collect(),
        )
    });
    apply_fan_caps_to_device_caps(&mut caps, &initial_fan_state.caps);
    if hw_snapshot.fan_rows.is_empty() {
        caps.notes
            .push("Fan telemetry via hwmon: no fan inputs detected.".to_string());
    } else {
        caps.notes.push(format!(
            "Fan telemetry via hwmon: {} RPM endpoint(s) detected, {} fresh numeric sample(s).",
            hw_snapshot.fan_rows.len(),
            hw_snapshot.fans_rpm.len()
        ));
    }
    caps.notes.push(format!(
        "Fan control backend: {} (manual_percent={}, rpm_target={}, curves={}, sync={}, boost={}).",
        initial_fan_state.caps.fan_backend,
        initial_fan_state.caps.has_fan_manual_percent,
        initial_fan_state.caps.has_fan_manual_rpm_target,
        initial_fan_state.caps.has_fan_curves,
        initial_fan_state.caps.has_fan_sync_control,
        initial_fan_state.caps.has_fan_boost,
    ));
    for endpoint in &initial_fan_state.caps.endpoints {
        caps.endpoints.push(format!("fan:{endpoint}"));
    }
    let kbd_backlight_detected = kbd_backlight.is_some() || detect_kbd_backlight();
    caps.has_aura = aura.is_some() || native_aura_supported;
    caps.has_kbd_backlight = kbd_backlight_detected;
    let sysfs_writable = kbd_backlight
        .as_ref()
        .map(KbdBacklightSysfs::can_set_brightness)
        .unwrap_or(false);
    caps.kbd_backlight_access = lighting_access_from_backend_flags(
        aura.as_ref().is_some_and(AuraProvider::can_set_brightness),
        kbd_backlight.is_some(),
        sysfs_writable,
        kbd_backlight_detected,
        kbd_backlight_probe_error.as_deref(),
    );
    if let Some(err) = &kbd_backlight_probe_error {
        caps.notes
            .push(format!("keyboard backlight probing failed: {err}"));
    }
    // Ownership starts empty. An active curve observed at startup may belong
    // to firmware or another tool and must not be restored by this daemon on
    // shutdown merely because it was observed.
    let mut control_state = ControlState {
        fan_mode: initial_fan_state.mode,
        ..ControlState::default()
    };

    if let Some(aura) = &aura {
        caps.endpoints.push(aura.endpoint_tag());
        if native_aura_supported {
            caps.notes.push(
                "Verified native Aura HID was also detected but is suppressed because asusd owns the preferred Aura backend."
                    .to_string(),
            );
        }
    } else if native_aura_supported {
        caps.endpoints
            .push("native-aura-hid:0b05:19b6:interface-00".to_string());
        caps.notes.push(
            "Verified native Aura HID detected for G615JM; high-level writes require the privileged helper."
                .to_string(),
        );
    }
    if let Some(err) = &aura_probe_error {
        caps.notes.push(format!("asusd Aura probe failed: {err}"));
    }
    caps.notes.extend(aura_probe_notes);
    let mut startup_lighting_diagnostics = build_lighting_diagnostics(
        kbd_backlight.as_ref(),
        kbd_backlight_detected,
        kbd_backlight_probe_error.as_deref(),
        aura.as_ref(),
        &aura_probe_diagnostics,
        None,
        aura_probe_error.as_deref(),
    );
    native_aura_hid.populate_diagnostics(&mut startup_lighting_diagnostics);
    apply_native_hid_diagnostics_selection(
        &mut startup_lighting_diagnostics,
        aura_probe_diagnostics.service_detected,
        native_aura_identity_supported,
    );
    caps.notes.push(startup_lighting_diagnostics.summary_line());
    caps.lighting_backend = startup_lighting_diagnostics.active_backend.clone();
    if let Some(warning) = &startup_lighting_diagnostics.permission_warning {
        caps.notes.push(warning.clone());
    }
    if let Some(reason) = &startup_lighting_diagnostics.unavailable_reason {
        caps.notes.push(reason.clone());
    }
    if let Some(action) = &startup_lighting_diagnostics.recommended_action {
        caps.notes
            .push(format!("Lighting recommended action: {action}"));
    }

    if let Some(kbd) = &kbd_backlight {
        caps.endpoints.push(format!("sysfs-led:{}", kbd.led_name()));
        caps.notes.push(format!(
            "Keyboard backlight via {} (max {}, writable={}).",
            kbd.led_name(),
            kbd.max_brightness(),
            kbd.can_set_brightness()
        ));
    }

    caps.notes.push(format!(
        "CPU controls: cpufreq={}, epp={}, boost={}, writable={}.",
        cpu_caps.has_cpufreq, cpu_caps.has_epp, cpu_caps.has_boost_toggle, cpu_caps.policy_writable
    ));
    if cpu_caps.has_package_power {
        caps.notes
            .push("CPU package power telemetry via RAPL is available.".to_string());
    }
    for path in &cpu_caps.sysfs_paths {
        caps.endpoints.push(format!("cpu-sysfs:{path}"));
    }

    match &asusd {
        Some(provider) => {
            caps.endpoints
                .push(format!("asusd-platform:{}", provider.endpoint_tag()));
            match provider.probe_caps().await {
                Ok(pcaps) => {
                    caps.has_profiles = pcaps.has_profiles;
                    caps.has_charge_limit = pcaps.has_charge_limit;
                    if pcaps.has_charge_limit {
                        caps.battery_limit_backend = "asusd".to_string();
                        caps.battery_limit_authorization = "external_service".to_string();
                    }
                    caps.profile_access = if pcaps.has_profiles {
                        FeatureAvailability::new(
                            FeatureAccessState::Available,
                            "Performance profiles are available through asusd.",
                        )
                    } else {
                        FeatureAvailability::new(
                            FeatureAccessState::Unsupported,
                            "asusd is available, but this machine does not expose ASUS performance profiles.",
                        )
                    };
                    caps.charge_limit_access = if pcaps.has_charge_limit {
                        FeatureAvailability::new(
                            FeatureAccessState::Available,
                            "Battery charge-limit control is available through asusd.",
                        )
                    } else {
                        FeatureAvailability::new(
                            FeatureAccessState::Unsupported,
                            "asusd is available, but this machine does not expose battery charge-limit control.",
                        )
                    };
                    if !pcaps.profile_choices.is_empty() {
                        let choices = pcaps
                            .profile_choices
                            .iter()
                            .map(|p| profile_to_str(p.clone()))
                            .collect::<Vec<_>>()
                            .join(", ");
                        caps.notes
                            .push(format!("asusd profiles available: {choices}"));
                    }
                }
                Err(e) => {
                    caps.profile_access = FeatureAvailability::new(
                        FeatureAccessState::TemporarilyUnavailable,
                        "asusd is present, but profile support could not be confirmed right now.",
                    );
                    caps.charge_limit_access = FeatureAvailability::new(
                        FeatureAccessState::TemporarilyUnavailable,
                        "asusd is present, but charge-limit support could not be confirmed right now.",
                    );
                    caps.notes
                        .push(format!("asusd platform probing failed: {e}"));
                }
            }

            if caps.has_profiles {
                match provider.get_profile().await {
                    Ok(v) => control_state.profile = Some(v),
                    Err(e) => caps
                        .notes
                        .push(format!("could not read current profile from asusd: {e}")),
                }
            }
            if caps.has_charge_limit {
                match provider.get_limit().await {
                    Ok(v) => control_state.battery_limit = Some(v),
                    Err(e) => caps
                        .notes
                        .push(format!("could not read charge limit from asusd: {e}")),
                }
            }
        }
        None => {
            if let Some(err) = &asusd_connect_error {
                caps.profile_access = FeatureAvailability::new(
                    FeatureAccessState::TemporarilyUnavailable,
                    "Performance profiles need asusd, but the system backend could not be reached right now.",
                );
                caps.charge_limit_access = FeatureAvailability::new(
                    FeatureAccessState::TemporarilyUnavailable,
                    "Charge-limit control needs asusd, but the system backend could not be reached right now.",
                );
                caps.notes.push(format!("asusd connect failed: {err}"));
            } else {
                caps.profile_access = FeatureAvailability::new(
                    FeatureAccessState::MissingBackend,
                    "Install and start asusd to enable performance profiles.",
                );
                caps.charge_limit_access = FeatureAvailability::new(
                    FeatureAccessState::MissingBackend,
                    "Install and start asusd to enable charge-limit control.",
                );
                caps.notes
                    .push("asusd not detected; profile/charge controls disabled.".to_string());
            }
        }
    }

    if caps.battery_limit_backend != "asusd" {
        match &battery_charge_limit {
            Some(control) => {
                caps.has_charge_limit = true;
                caps.battery_limit_backend = "power_supply_sysfs".to_string();
                caps.battery_limit_direct_write = control.can_write_directly();
                caps.charge_limit_access = if caps.battery_limit_direct_write {
                    FeatureAvailability::new(
                        FeatureAccessState::Available,
                        "Battery charge-limit control is directly writable through the standard Linux power-supply interface.",
                    )
                } else {
                    FeatureAvailability::new(
                        FeatureAccessState::PermissionDenied,
                        "Battery charge-limit control is supported, but the standard Linux endpoint requires administrator access.",
                    )
                };
                match control.read_limit() {
                    Ok(value) => control_state.battery_limit = Some(value),
                    Err(error) => caps.notes.push(format!(
                        "could not read standard battery charge limit: {error}"
                    )),
                }
            }
            None => {
                if let Some(error) = &battery_charge_limit_probe_error {
                    caps.notes
                        .push(format!("battery charge-limit fallback rejected: {error}"));
                }
            }
        }
    }

    match &supergfx {
        Some(provider) => {
            caps.endpoints
                .push(format!("supergfxd:{}", provider.endpoint_tag()));
            match provider.probe_caps().await {
                Ok(gcaps) => {
                    apply_supergfx_probe_to_caps(&mut caps, &gcaps);
                    if !gcaps.raw_supported_modes.is_empty() {
                        caps.notes.push(format!(
                            "supergfxd supported modes: {}",
                            gcaps.raw_supported_modes.join(", ")
                        ));
                    }
                }
                Err(e) => {
                    caps.gpu_backend = "supergfxd".to_string();
                    caps.gpu_external_authorization = "external_service".to_string();
                    caps.gpu_switch_state = GpuSwitchState::Unavailable;
                    caps.gpu_switch_hint =
                        "supergfxd GPU capabilities could not be read right now.".to_string();
                    caps.gpu_mode_access = FeatureAvailability::new(
                        FeatureAccessState::TemporarilyUnavailable,
                        "supergfxd is present, but GPU mode support could not be confirmed right now.",
                    );
                    caps.notes.push(format!("supergfxd probing failed: {e}"));
                }
            }

            if caps.has_gpu_modes {
                match provider.get_mode().await {
                    Ok(v) => control_state.gpu_mode = Some(v),
                    Err(e) => caps.notes.push(format!(
                        "could not read current GPU mode from supergfxd: {e}"
                    )),
                }
            }
        }
        None => {
            apply_supergfx_unavailable_to_caps(&mut caps, supergfx_connect_error.is_some());
            if let Some(err) = &supergfx_connect_error {
                caps.notes.push(format!("supergfxd connect failed: {err}"));
            } else {
                caps.notes
                    .push("supergfxd not detected; GPU mode controls disabled.".to_string());
            }
        }
    }

    // Diagnostics: include relevant system bus names (no asusd/supergfxd hardcoding).
    let re =
        Regex::new("(?i)asus|rog|aura|kbd|keyboard|supergfx|power|upower").expect("valid regex");
    if let Ok(names) = rog_providers::dbus::list_system_bus_names_matching(&re).await {
        for n in names {
            caps.endpoints.push(format!("system-bus-name:{n}"));
        }
    }

    let has_profiles = caps.has_profiles;
    let battery_backend = caps.battery_limit_backend.clone();
    let has_gpu_modes = caps.has_gpu_modes;
    let privileged_status = privileged_client::probe().await;
    apply_battery_privilege_to_caps(&mut caps, &privileged_status);
    let cpu_authorization = if privileged_status.privileged_helper_reachable
        && privileged_status.privileged_helper_compatible
        && privileged_status.polkit_available
        && privileged_status
            .privileged_categories_available
            .contains(&rog_core::PrivilegedCategory::Cpu)
    {
        if privileged_status.authorization_state == rog_core::AuthorizationState::Authorized {
            CpuAuthorization::Authorized
        } else {
            CpuAuthorization::Required
        }
    } else {
        CpuAuthorization::Unavailable
    };
    caps.kbd_backlight_access = lighting_access_with_privilege(
        aura.as_ref().is_some_and(AuraProvider::can_set_brightness),
        kbd_backlight.as_ref(),
        &privileged_status,
        "not_checked",
    );
    let mut initial_fan_state = initial_fan_state;
    apply_fan_privilege_to_state(&mut initial_fan_state, &privileged_status, "not_checked");
    let mut init_state = AppState::new(caps, hw_snapshot);
    init_state.fan_state = initial_fan_state;
    init_state.cpu_caps = cpu_caps.clone();
    init_state.cpu = initial_cpu;
    let mut policy = PolicyState::new(PolicyConfig::default());
    policy.set_enabled(app_config.automation.enabled);
    policy.set_manual_override(app_config.automation.manual_override);
    let automation_status = if !app_config.automation.enabled {
        AutomationRuntimeStatus::default()
    } else if app_config.automation.manual_override {
        AutomationRuntimeStatus {
            state: "manual_override",
            explanation: "Automation remains paused after a manual hardware action.".into(),
            ..AutomationRuntimeStatus::default()
        }
    } else {
        AutomationRuntimeStatus {
            state: "monitoring",
            explanation: "Waiting for a stable AC/Battery reading.".into(),
            ..AutomationRuntimeStatus::default()
        }
    };
    let shared = Arc::new(SharedState {
        inner: RwLock::new(init_state),
        storage: RwLock::new(rog_core::StorageState {
            status: "detecting".into(),
            ..Default::default()
        }),
        control: RwLock::new(control_state),
        config: RwLock::new(app_config),
        config_path: app_config_path,
        cpu_privilege: RwLock::new(CpuPrivilegeState {
            status: privileged_status,
            authorization: cpu_authorization,
        }),
        fan_authorization: RwLock::new("not_checked".to_string()),
        lighting_authorization: RwLock::new("not_checked".to_string()),
        native_lighting: RwLock::new(NativeLightingState::default()),
        policy: RwLock::new(policy),
        power_freshness: Mutex::new(initial_power_freshness_barrier()),
        automation_status: RwLock::new(automation_status),
        automation_retry: Mutex::new(AutomationRetryRuntime::default()),
        automation_write_gate: Mutex::new(()),
        hardware_control_lock: tokio::sync::Mutex::new(()),
        storage_operation_lock: tokio::sync::Mutex::new(()),
        storage_operation_uncertain: AtomicBool::new(storage_execution::pending_marker_unresolved()),
        automation_generation: AtomicU64::new(0),
    });

    // Export DBus service on the session bus.
    let daemon = RogHelperDaemon::new(
        shared.clone(),
        kbd_backlight.clone(),
        kbd_backlight_detected,
        kbd_backlight_probe_error.clone(),
        aura.clone(),
        aura_probe_diagnostics.clone(),
        native_aura_hid.clone(),
        asusd.clone(),
        supergfx.clone(),
        cpu.clone(),
        hwmon.clone(),
        battery_charge_limit.clone(),
    );
    daemon.set_cpu_caps(cpu_caps.clone());
    let daemon_iface = daemon.clone();
    let _conn = connection::Builder::session()?
        .name(DBUS_NAME)?
        .serve_at(DBUS_PATH, daemon_iface)?
        .build()
        .await?;

    info!("DBus service online: {DBUS_NAME} {DBUS_PATH} ({DBUS_IFACE})");

    let storage_state = shared.clone();
    tokio::spawn(async move {
        let mut provider = rog_providers::storage::StorageProvider::new();
        let mut last_topology = HashMap::<String, Vec<rog_core::StorageTopology>>::new();
        let mut last_raw_topology = HashMap::<String, Vec<rog_core::StorageTopology>>::new();
        let mut last_topology_check = None::<Instant>;
        let mut ticker = interval(Duration::from_secs(1));
        loop {
            ticker.tick().await;
            let result = tokio::task::spawn_blocking(move || {
                let sample = provider.sample();
                (provider, sample)
            })
            .await;
            let (next_provider, mut sample) = match result {
                Ok(value) => value,
                Err(error) => {
                    warn!("storage sampling task failed: {error}");
                    break;
                }
            };
            provider = next_provider;
            let live_ids = sample
                .drives
                .iter()
                .map(|drive| drive.id.as_str())
                .collect::<std::collections::HashSet<_>>();
            let mut changed_geometry = last_topology.len() != live_ids.len();
            last_topology.retain(|id, _| live_ids.contains(id.as_str()));
            last_raw_topology.retain(|id, _| live_ids.contains(id.as_str()));
            let raw_topology = sample
                .drives
                .iter()
                .map(|drive| (drive.id.clone(), drive.topologies.clone()))
                .collect::<HashMap<_, _>>();
            for drive in &mut sample.drives {
                if let (Some(previous), Some(previous_raw)) = (
                    last_topology.get(&drive.id),
                    last_raw_topology.get(&drive.id),
                ) {
                    let same_geometry = same_raw_topology(previous_raw, &drive.topologies);
                    if same_geometry {
                        drive.topologies.clone_from(previous);
                    } else {
                        changed_geometry = true;
                    }
                } else {
                    changed_geometry = true;
                }
            }
            if changed_geometry
                || last_topology_check.is_none_or(|at| at.elapsed() >= Duration::from_secs(15))
            {
                rog_providers::storage::enrich_topology_from_udisks(&mut sample).await;
                last_topology = sample
                    .drives
                    .iter()
                    .map(|drive| (drive.id.clone(), drive.topologies.clone()))
                    .collect();
                last_raw_topology = raw_topology;
                last_topology_check = Some(Instant::now());
            }
            let mut current = storage_state
                .storage
                .write()
                .expect("storage lock poisoned");
            for drive in &mut sample.drives {
                if let Some(previous) = current.drives.iter().find(|old| old.id == drive.id) {
                    drive.health = previous.health.clone();
                }
            }
            *current = sample;
        }
    });

    let health_state = shared.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let mut ticker = interval(Duration::from_secs(600));
        loop {
            ticker.tick().await;
            let drives = health_state
                .storage
                .read()
                .expect("storage lock poisoned")
                .drives
                .clone();
            for drive in drives {
                let id = drive.id.clone();
                let cached = rog_providers::storage_health::read_cached_udisks_health(&drive).await;
                let retry = drive.kind == "ssd"
                    && cached.as_ref().is_none_or(|health| {
                        matches!(health.state.as_str(), "stale" | "unsupported" | "unknown")
                    });
                let result = if retry {
                    let direct = tokio::task::spawn_blocking(move || {
                        rog_providers::storage_health::read_health(&drive)
                    })
                    .await
                    .ok();
                    choose_storage_health(cached, direct)
                } else {
                    cached
                };
                if let Some(health) = result {
                    if let Some(current) = health_state
                        .storage
                        .write()
                        .expect("storage lock poisoned")
                        .drives
                        .iter_mut()
                        .find(|current| current.id == id)
                    {
                        current.health = health;
                    }
                }
            }
        }
    });

    // Telemetry loop.
    let mut ticker = interval(Duration::from_secs(1));
    let mut thermal_history = ThermalHistory::default();
    let mut thermal_diagnostics = ThermalDiagnosticEngine::default();
    let mut last_thermal_history = Vec::new();
    let mut thermal_history_clock_discontinuity = false;
    let mut last_swap: Option<(u64, u64, u64)> = None; // (ts_ms, pswpin, pswpout)
    let mut next_fan_probe_recovery_ms = 0;
    let mut next_top_update_ms: u64 = 0;
    let mut cached_top_rows: Option<Vec<rog_core::TopProcessMem>> = None;
    let mut cached_top_text: Option<String> = None;
    let mut next_nvidia_update_ms: u64 = 0;
    let mut cached_nvidia = None;
    let mut cached_nvidia_sampled_at_ms = None;
    let mut nvidia_status = "nvidia-smi not checked yet".to_string();
    let mut nvidia_warning: Option<String> = None;
    let mut next_fan_guardian_update_ms = 0;
    let mut cached_fan_guardian_status = None;
    let mut suspend_gap_detector = SuspendGapDetector::default();
    let sleep_daemon = daemon.clone();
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
            match zbus::Connection::system().await {
                Ok(connection) => {
                    match zbus::MessageStream::for_match_rule(rule.clone(), &connection, Some(8))
                        .await
                    {
                        Ok(mut stream) => {
                            while let Some(message) = stream.next().await {
                                match message {
                                    Ok(message) => match message.body().deserialize::<bool>() {
                                        Ok(preparing) => {
                                            sleep_daemon.observe_sleep_signal(preparing)
                                        }
                                        Err(error) => {
                                            warn!("invalid logind PrepareForSleep signal; invalidating battery freshness: {error}");
                                            sleep_daemon.invalidate_power_freshness(
                                                FreshnessEvent::ClockAnomaly,
                                                "invalid logind sleep signal",
                                            );
                                        }
                                    },
                                    Err(error) => {
                                        warn!("logind signal stream failed; invalidating battery freshness: {error}");
                                        sleep_daemon.invalidate_power_freshness(
                                            FreshnessEvent::ClockAnomaly,
                                            "logind signal stream failure",
                                        );
                                        break;
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            warn!("logind sleep signal subscription unavailable; clock-gap detection remains active: {error}");
                        }
                    }
                }
                Err(error) => {
                    warn!("system D-Bus unavailable for logind suspend signals; clock-gap detection remains active: {error}");
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let mut warnings = Vec::new();
                let mut battery_source_sample = None;
                let mut thermal_resume_gap = false;
                let history_timestamp_ms = rog_providers::upower::clock_boottime_ms().ok();
                match (
                    history_timestamp_ms,
                    rog_providers::upower::clock_monotonic_ms(),
                ) {
                    (Some(boottime_ms), Ok(monotonic_ms)) => {
                        match suspend_gap_detector.observe(boottime_ms, monotonic_ms) {
                            ClockObservation::Resumed { gap_ms } => {
                                thermal_resume_gap = true;
                                daemon.invalidate_power_freshness(
                                    FreshnessEvent::ClockResume,
                                    "CLOCK_BOOTTIME resume gap",
                                );
                                warnings.push(format!(
                                    "suspend/resume freshness barrier activated after {gap_ms}ms clock gap"
                                ));
                            }
                            ClockObservation::Anomaly => {
                                daemon.invalidate_power_freshness(
                                    FreshnessEvent::ClockAnomaly,
                                    "clock regression or anomaly",
                                );
                                warnings.push("clock anomaly; battery automation freshness invalidated".into());
                            }
                            ClockObservation::Baseline | ClockObservation::Steady => {}
                        }
                    }
                    _ => {
                        thermal_history_clock_discontinuity |= history_timestamp_ms.is_none();
                        suspend_gap_detector.reset();
                        daemon.invalidate_power_freshness(
                            FreshnessEvent::ClockAnomaly,
                            "suspend detection clock unavailable",
                        );
                        warnings.push("suspend detection clocks unavailable; battery automation remains blocked".into());
                    }
                }
                let cpu_caps = cpu.probe_caps();
                daemon.set_cpu_caps(cpu_caps.clone());

                let mut telemetry = hwmon.read_snapshot().unwrap_or_else(|e| {
                    warnings.push(format!("hwmon unavailable: {e}"));
                    TelemetrySnapshot::empty_now(now_ms())
                });
                let mut gpu_temp_collected_at_ms =
                    telemetry.gpu_temp_c.map(|_| telemetry.timestamp_ms);
                telemetry.thermal_sensors = thermal_sensors.read_sensors();

                // Best-effort memory (RAM/swap) telemetry from procfs.
                match memory.read_snapshot() {
                    Ok(mem) => {
                        telemetry.mem_total_bytes = mem.mem_total_bytes;
                        telemetry.mem_used_bytes = mem.mem_used_bytes;
                        telemetry.mem_used_percent = mem.mem_used_percent;
                        telemetry.mem_available_bytes = mem.mem_available_bytes;
                        telemetry.mem_free_bytes = mem.mem_free_bytes;
                        telemetry.mem_cached_bytes = mem.mem_cached_bytes;
                        telemetry.mem_buffers_bytes = mem.mem_buffers_bytes;
                        telemetry.mem_shared_bytes = mem.mem_shared_bytes;
                        telemetry.mem_anon_bytes = mem.mem_anon_bytes;

                        telemetry.swap_total_bytes = mem.swap_total_bytes;
                        telemetry.swap_used_bytes = mem.swap_used_bytes;
                        telemetry.swap_free_bytes = mem.swap_free_bytes;
                        telemetry.zram_total_bytes = mem.zram_total_bytes;
                        telemetry.zram_used_bytes = mem.zram_used_bytes;
                        telemetry.zswap_enabled = mem.zswap_enabled;

                        telemetry.psi_mem_some_avg10 = mem.psi_mem_some_avg10;
                        telemetry.psi_mem_some_avg60 = mem.psi_mem_some_avg60;
                        telemetry.psi_mem_some_avg300 = mem.psi_mem_some_avg300;
                        telemetry.psi_mem_full_avg10 = mem.psi_mem_full_avg10;
                        telemetry.psi_mem_full_avg60 = mem.psi_mem_full_avg60;
                        telemetry.psi_mem_full_avg300 = mem.psi_mem_full_avg300;

                        telemetry.mem_active_bytes = mem.mem_active_bytes;
                        telemetry.mem_inactive_bytes = mem.mem_inactive_bytes;
                        telemetry.mem_dirty_bytes = mem.mem_dirty_bytes;
                        telemetry.mem_writeback_bytes = mem.mem_writeback_bytes;
                        telemetry.mem_slab_bytes = mem.mem_slab_bytes;
                        telemetry.mem_sreclaimable_bytes = mem.mem_sreclaimable_bytes;
                        telemetry.mem_sunreclaim_bytes = mem.mem_sunreclaim_bytes;
                        telemetry.mem_pagetables_bytes = mem.mem_pagetables_bytes;
                        telemetry.mem_kernelstack_bytes = mem.mem_kernelstack_bytes;
                        telemetry.mem_mapped_bytes = mem.mem_mapped_bytes;
                    }
                    Err(e) => warnings.push(format!("memory telemetry unavailable: {e}")),
                }

                // Swap in/out rate (vmstat deltas).
                match memory.read_vmstat_swap_counters() {
                    Ok(Some(c)) => {
                        let now = now_ms();
                        if let Some((prev_ts, prev_in, prev_out)) = last_swap {
                            let dt_ms = now.saturating_sub(prev_ts);
                            if dt_ms > 0 {
                                let dt_s = (dt_ms as f32) / 1000.0;
                                if c.pswpin_pages >= prev_in {
                                    let din = (c.pswpin_pages - prev_in) as f32 / dt_s;
                                    telemetry.swap_in_pages_per_s = Some(din);
                                }
                                if c.pswpout_pages >= prev_out {
                                    let dout = (c.pswpout_pages - prev_out) as f32 / dt_s;
                                    telemetry.swap_out_pages_per_s = Some(dout);
                                }
                            }
                        }
                        last_swap = Some((now, c.pswpin_pages, c.pswpout_pages));
                    }
                    Ok(None) => {}
                    Err(e) => warnings.push(format!("vmstat unavailable: {e}")),
                }

                // Top memory users (update less frequently to keep proc scanning cheap).
                let now = now_ms();
                if now >= next_top_update_ms {
                    match memory.read_top_memory_processes_rows(10) {
                        Ok(rows) => {
                            cached_top_text = Some(format_top_processes_text(&rows));
                            cached_top_rows = Some(rows);
                        }
                        Err(e) => warnings.push(format!("top processes unavailable: {e}")),
                    }
                    next_top_update_ms = now.saturating_add(5_000);
                }
                telemetry.mem_top_processes = cached_top_text.clone();
                telemetry.mem_top_processes_rows = cached_top_rows.clone();

                // Best-effort battery details via sysfs (fills gaps UPower might not expose).
                match power_supply.read_battery_status() {
                    Ok(st) => {
                        telemetry.battery_health_percent =
                            telemetry.battery_health_percent.or(st.battery_health_percent);
                        telemetry.battery_capacity =
                            telemetry.battery_capacity.or(st.battery_capacity);
                        telemetry.battery_cycle_count =
                            telemetry.battery_cycle_count.or(st.battery_cycle_count);
                        telemetry.battery_charge_power_w =
                            telemetry.battery_charge_power_w.or(st.battery_charge_power_w);
                        telemetry.battery_discharge_power_w =
                            telemetry.battery_discharge_power_w.or(st.battery_discharge_power_w);
                        telemetry.battery_state = telemetry.battery_state.or(st.battery_state);
                    }
                    Err(e) => warnings.push(format!("power_supply sysfs unavailable: {e}")),
                }

                // Best-effort NVIDIA telemetry (read-only). One multi-field query runs at most
                // every three seconds; its cached sample remains visible between daemon ticks.
                let poll_now_ms = now_ms();
                if poll_now_ms >= next_nvidia_update_ms {
                    next_nvidia_update_ms = poll_now_ms.saturating_add(3_000);
                    match nvidia.read_telemetry().await {
                        Ok(Some(sample)) => {
                            let missing = sample.unavailable_field_count();
                            nvidia_status = if missing == 0 {
                                format!(
                                    "nvidia-smi available · GPU {} detected ({})",
                                    sample.index, sample.name
                                )
                            } else {
                                format!(
                                    "nvidia-smi available · GPU {} detected ({}) · {missing} optional field(s) unavailable",
                                    sample.index, sample.name
                                )
                            };
                            cached_nvidia = Some(sample);
                            cached_nvidia_sampled_at_ms = Some(poll_now_ms);
                            nvidia_warning = None;
                        }
                        Ok(None) => {
                            cached_nvidia = None;
                            cached_nvidia_sampled_at_ms = None;
                            nvidia_status =
                                "nvidia-smi unavailable or no NVIDIA GPU is currently queryable"
                                    .to_string();
                            nvidia_warning = None;
                        }
                        Err(error) => {
                            cached_nvidia = None;
                            cached_nvidia_sampled_at_ms = None;
                            nvidia_status = format!("nvidia-smi telemetry unavailable: {error}");
                            nvidia_warning = Some(nvidia_status.clone());
                        }
                    }
                }
                telemetry.gpu_telemetry_status = Some(nvidia_status.clone());
                if let Some(warning) = nvidia_warning.clone() {
                    warnings.push(warning);
                }
                if let Some(sample) = cached_nvidia.as_ref() {
                    telemetry.gpu_telemetry_provider = Some("nvidia-smi".to_string());
                    telemetry.gpu_name = Some(sample.name.clone());
                    telemetry.gpu_uuid = Some(sample.uuid.clone());
                    telemetry.gpu_pci_bus_id = Some(sample.pci_bus_id.clone());
                    telemetry.gpu_index = Some(sample.index);
                    telemetry.gpu_usage_percent = sample.usage_percent;
                    telemetry.gpu_vram_used_bytes = sample.vram_used_bytes;
                    telemetry.gpu_vram_total_bytes = sample.vram_total_bytes;
                    telemetry.gpu_core_clock_mhz = sample.core_clock_mhz;
                    telemetry.gpu_memory_clock_mhz = sample.memory_clock_mhz;
                    telemetry.gpu_power_w = sample.power_w;
                    if let Some(temp) = sample.temperature_c {
                        telemetry
                            .temps_c
                            .insert("nvidia-smi:gpu_temp".to_string(), temp);
                        // hwmon remains the primary source when it already reported a GPU temp.
                        if telemetry.gpu_temp_c.is_none() {
                            telemetry.gpu_temp_c = Some(temp);
                            gpu_temp_collected_at_ms = cached_nvidia_sampled_at_ms;
                        }
                    }
                }
                telemetry.gpu_temp_collected_at_ms = gpu_temp_collected_at_ms;

                let upower_was_disconnected = upower.is_none();
                let upower_connect_error = if upower_was_disconnected {
                    reconnect_optional_provider(
                        &mut upower,
                        &mut upower_retry,
                        Instant::now(),
                        UPowerProvider::connect_system,
                    )
                    .await
                    .err()
                } else {
                    None
                };
                if upower_was_disconnected && upower.is_some() {
                    daemon.invalidate_power_freshness(
                        FreshnessEvent::UPowerReconnect,
                        "UPower reconnection",
                    );
                }
                if let Some(provider) = &upower {
                    match provider.read_status().await {
                        Ok(status) => {
                            upower_retry.succeeded(Instant::now());
                            battery_source_sample = Some(status.battery_source_sample);
                            apply_upower_status(&mut telemetry, Some(status));
                        }
                        Err(error) => {
                            daemon.invalidate_power_freshness(
                                FreshnessEvent::UPowerReconnect,
                                "UPower read failure",
                            );
                            upower = None;
                            upower_retry.failed(Instant::now());
                            let retry_seconds = upower_retry.seconds_until_retry(Instant::now());
                            warnings.push(format!(
                                "UPower read failed; reconnect scheduled in {}s: {error}",
                                retry_seconds
                            ));
                        }
                    }
                } else {
                    let retry_seconds = upower_retry.seconds_until_retry(Instant::now());
                    warnings.push(match upower_connect_error {
                        Some(error) => format!(
                            "UPower/system D-Bus unavailable; retrying in {retry_seconds}s: {error}"
                        ),
                        None => format!(
                            "UPower disconnected; retry scheduled in {retry_seconds}s"
                        ),
                    });
                }

                if let Some(kbd) = &kbd_backlight {
                    if !kbd.can_set_brightness() {
                        warnings.push(format!(
                            "Keyboard backlight ({}) requires a supported provider or the optional privileged helper.",
                            kbd.led_name()
                        ));
                    }
                }
                if let Some(cpu_warning) = cpu_access_warning(&cpu_caps) {
                    warnings.push(cpu_warning);
                }

                match cpu.read_snapshot(now_ms(), telemetry.cpu_temp_c) {
                    Ok(cpu_snapshot) => daemon.set_cpu_telemetry(cpu_snapshot),
                    Err(e) => warnings.push(format!("cpu telemetry unavailable: {e}")),
                }

                match hwmon.fan_state() {
                    Ok(mut fan_state) => {
                        let guardian_now_ms = now_ms();
                        if guardian_now_ms >= next_fan_guardian_update_ms {
                            next_fan_guardian_update_ms = guardian_now_ms.saturating_add(5_000);
                            cached_fan_guardian_status =
                                privileged_client::get_fan_guardian_status().await;
                        }
                        fan_state.guardian_status = cached_fan_guardian_status.clone();
                        let mut current_mode = daemon.read_control_state().fan_mode;
                        if current_mode == FanControlMode::Curve {
                            let old_owned = daemon
                                .read_control_state()
                                .fan_curve_owned_fan_ids;
                            if !old_owned.is_empty() {
                                let remaining = unresolved_owned_fan_curves(
                                    &old_owned,
                                    &fan_state.fans,
                                );
                                daemon
                                    .state
                                    .control
                                    .write()
                                    .expect("rwlock poisoned")
                                    .fan_curve_owned_fan_ids = remaining.clone();
                                if remaining.is_empty() {
                                    daemon.update_fan_control_state(
                                        FanControlMode::Auto,
                                        "All daemon-owned fan channels read back in Auto/BIOS mode.",
                                        None,
                                    );
                                    current_mode = FanControlMode::Auto;
                                } else {
                                    current_mode = FanControlMode::Curve;
                                }
                            }
                        }
                        let owned_fan_ids = daemon
                            .read_control_state()
                            .fan_curve_owned_fan_ids;
                        let temp_missing = fan_safety_temperature_missing(
                            &owned_fan_ids,
                            telemetry.cpu_temp_c,
                            telemetry.gpu_temp_c,
                        );
                        let sensor_missing =
                            fan_safety_sensor_missing(&owned_fan_ids, &fan_state.fans);
                        let critical_temp = telemetry
                            .cpu_temp_c
                            .into_iter()
                            .chain(telemetry.gpu_temp_c)
                            .any(|temp| temp >= 95.0);
                        if matches!(
                            current_mode,
                            FanControlMode::ManualPercent
                                | FanControlMode::ManualRpmTarget
                                | FanControlMode::Curve
                                | FanControlMode::FullSpeedBoost
                        ) && (temp_missing || sensor_missing || critical_temp)
                        {
                            let reason = if critical_temp {
                                "critical temperature threshold reached"
                            } else if sensor_missing {
                                "owned fan RPM sensor is missing or stale"
                            } else {
                                "owned fan role temperature is missing or invalid"
                            };
                            match restore_fans_without_prompt().await {
                                Ok(()) => {
                                    if owned_fan_ids.is_empty() {
                                        warnings.push(format!(
                                            "fan safety recovery after {reason} completed without owned-channel readback; state remains unresolved"
                                        ));
                                    } else {
                                        match hwmon.fan_state() {
                                            Ok(recovered_state) => {
                                                let remaining = unresolved_owned_fan_curves(
                                                    &owned_fan_ids,
                                                    &recovered_state.fans,
                                                );
                                                daemon
                                                    .state
                                                    .control
                                                    .write()
                                                    .expect("rwlock poisoned")
                                                    .fan_curve_owned_fan_ids = remaining.clone();
                                                fan_state = recovered_state;
                                                if fan_recovery_confirmed(
                                                    &owned_fan_ids,
                                                    &fan_state.fans,
                                                ) {
                                                    warnings.push(format!(
                                                        "fan safety restore after {reason} was confirmed by Auto/BIOS readback"
                                                    ));
                                                    daemon.update_fan_control_state(
                                                        FanControlMode::Auto,
                                                        format!("Safety restore after {reason} confirmed by Auto/BIOS readback."),
                                                        None,
                                                    );
                                                } else {
                                                    warnings.push(format!(
                                                        "fan safety recovery after {reason} did not confirm Auto/BIOS readback; owned channels remain unresolved"
                                                    ));
                                                }
                                            }
                                            Err(readback_error) => warnings.push(format!(
                                                "fan safety recovery after {reason} completed but Auto/BIOS readback failed: {readback_error}"
                                            )),
                                        }
                                    }
                                }
                                Err(err) => {
                                    warnings.push(format!("fan safety restore failed after {reason}: {err}"));
                                    let failed_mode = if daemon
                                        .read_control_state()
                                        .fan_curve_owned_fan_ids
                                        .is_empty()
                                    {
                                        FanControlMode::ReadOnly
                                    } else {
                                        FanControlMode::Curve
                                    };
                                    daemon.update_fan_control_state(
                                        failed_mode,
                                        format!("Safety restore failed after {reason}: {err}"),
                                        None,
                                    );
                                }
                            }
                        }
                        daemon.set_fan_state(fan_state);
                    }
                    Err(error) => {
                        warnings.push(format!("fan state unavailable: {error}"));
                        let now = now_ms();
                        if now >= next_fan_probe_recovery_ms {
                            next_fan_probe_recovery_ms = now.saturating_add(5_000);
                            match restore_fans_without_prompt().await {
                                Ok(()) => warnings.push(
                                    "fan state remains unknown; helper recovery call completed but Auto readback is unavailable"
                                        .to_string(),
                                ),
                                Err(recovery_error) => warnings.push(format!(
                                    "fan state remains unknown; helper recovery failed: {recovery_error}"
                                )),
                            }
                        } else {
                            warnings.push(
                                "fan recovery check is rate-limited while fan state remains unknown"
                                    .to_string(),
                            );
                        }
                    }
                }

                let mut current_profile = None;
                let mut current_gpu_mode = None;
                let mut current_battery_limit = None;

                if let Some(provider) = &asusd {
                    if has_profiles {
                        match provider.get_profile().await {
                            Ok(v) => current_profile = Some(v),
                            Err(e) => warnings.push(format!("profile read failed: {e}")),
                        }
                    }
                    if battery_backend == "asusd" {
                        match provider.get_limit().await {
                            Ok(v) => current_battery_limit = Some(v),
                            Err(e) => warnings.push(format!("charge limit read failed: {e}")),
                        }
                    }
                }
                if battery_backend == "power_supply_sysfs" {
                    if let Some(control) = &battery_charge_limit {
                        match control.read_limit() {
                            Ok(value) => current_battery_limit = Some(value),
                            Err(error) => warnings
                                .push(format!("charge limit read failed: {error}")),
                        }
                    }
                }

                if let Some(provider) = &supergfx {
                    if has_gpu_modes {
                        match provider.get_mode().await {
                            Ok(v) => current_gpu_mode = Some(v),
                            Err(e) => warnings.push(format!("GPU mode read failed: {e}")),
                        }
                        match provider.switch_status().await {
                            Ok(status) => {
                                daemon.update_gpu_switch_status(&status);
                                if status.state.blocks_new_switch() {
                                    warnings.push(format!("GPU switch hint: {}", status.hint));
                                }
                            }
                            Err(error) => warnings.push(format!(
                                "GPU switch readiness unavailable from supergfxd: {error}"
                            )),
                        }
                    }
                }

                let selected_history_ids = daemon.read_config().thermal_history.selected_sensor_ids;
                let recognized_fans = daemon.read_state().fan_state.fans;
                if let Some(history_timestamp_ms) = record_thermal_history_at_boottime_selected(
                    &mut thermal_history,
                    &mut telemetry,
                    history_timestamp_ms,
                    thermal_resume_gap || thermal_history_clock_discontinuity,
                    &selected_history_ids,
                    &recognized_fans,
                ) {
                    last_thermal_history.clone_from(&telemetry.thermal_history);
                    telemetry.thermal_diagnostics = thermal_diagnostics
                        .observe(&telemetry, history_timestamp_ms, thermal_resume_gap)
                        .iter()
                        .cloned()
                        .collect();
                    thermal_history_clock_discontinuity = false;
                } else {
                    telemetry.thermal_history.clone_from(&last_thermal_history);
                    telemetry.thermal_diagnostics = thermal_diagnostics.events().iter().cloned().collect();
                }
                daemon.set_control_state(current_profile, current_gpu_mode, current_battery_limit);
                daemon.set_telemetry(telemetry, warnings);
                let policy_telemetry = daemon.read_state().telemetry;
                daemon
                    .process_automation(&policy_telemetry, battery_source_sample)
                    .await;
            }
            signal = shutdown_signal() => {
                signal.context("listen for shutdown signal")?;
                info!("shutdown signal received; exiting");
                if matches!(
                    daemon.read_control_state().fan_mode,
                    FanControlMode::ManualPercent
                        | FanControlMode::ManualRpmTarget
                        | FanControlMode::Curve
                        | FanControlMode::FullSpeedBoost
                ) {
                    if let Err(err) = restore_fans_without_prompt().await {
                        warn!("fan auto restore on shutdown failed: {err}");
                    }
                }
                break;
            }
        }
    }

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

fn new_profile_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = PROFILE_ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("profile-{nanos:x}-{:x}-{sequence:x}", std::process::id())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn now_epoch_secs() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn detect_kbd_backlight() -> bool {
    // Best-effort sysfs check; capability-driven UI still needs provider support later.
    let Ok(entries) = std::fs::read_dir("/sys/class/leds") else {
        return false;
    };
    for ent in entries.flatten() {
        let Some(name) = ent.file_name().to_str().map(|s| s.to_ascii_lowercase()) else {
            continue;
        };
        if name.contains("kbd")
            || name.contains("kbd_backlight")
            || (name.contains("asus") && name.contains("keyboard"))
        {
            return true;
        }
    }
    false
}

fn lighting_access_from_backend_flags(
    aura_available: bool,
    sysfs_available: bool,
    sysfs_writable: bool,
    sysfs_detected: bool,
    sysfs_probe_error: Option<&str>,
) -> FeatureAvailability {
    if aura_available {
        return FeatureAvailability::new(
            FeatureAccessState::Available,
            "Keyboard lighting is available through ASUS Aura/RGB.",
        );
    }

    if sysfs_available {
        if sysfs_writable {
            FeatureAvailability::new(
                FeatureAccessState::Available,
                "Keyboard backlight is available through the sysfs LED backend.",
            )
        } else {
            FeatureAvailability::new(
                FeatureAccessState::PermissionDenied,
                "Keyboard backlight is detected, but writes are blocked for the current user.",
            )
        }
    } else if sysfs_probe_error.is_some() {
        FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            "Keyboard backlight hardware was detected, but the backend could not be opened right now.",
        )
    } else if sysfs_detected {
        FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            "Keyboard backlight hardware was detected, but the current backend is not ready yet.",
        )
    } else {
        FeatureAvailability::new(
            FeatureAccessState::Unsupported,
            "No keyboard lighting control was detected on this machine.",
        )
    }
}

fn lighting_helper_ready(status: &rog_core::PrivilegedStatus) -> bool {
    status.privileged_helper_reachable
        && status.privileged_helper_compatible
        && status.polkit_available
        && status
            .privileged_categories_available
            .contains(&rog_core::PrivilegedCategory::Lighting)
}

fn lighting_unavailable_status(status: &rog_core::PrivilegedStatus) -> &'static str {
    if !status.privileged_helper_installed {
        "helper_missing"
    } else if !status.privileged_helper_reachable {
        "dbus_activation_missing"
    } else if !status.privileged_helper_compatible {
        "helper_incompatible"
    } else if !status.polkit_available {
        "polkit_missing"
    } else if !status
        .privileged_categories_available
        .contains(&rog_core::PrivilegedCategory::Lighting)
    {
        "lighting_category_missing"
    } else {
        "read_only"
    }
}

fn apply_lighting_write_access(
    state: &mut LightingState,
    keyboard: Option<&KbdBacklightSysfs>,
    aura_brightness_writable: bool,
    status: &rog_core::PrivilegedStatus,
    authorization: &str,
) {
    let helper_ready = lighting_helper_ready(status);
    let native_rgb_privileged = state.backend_kind == LightingBackendKind::NativeAuraHid
        && rog_core::NATIVE_AURA_RGB_WRITES_ENABLED
        && helper_ready;
    let direct_brightness =
        aura_brightness_writable || keyboard.is_some_and(KbdBacklightSysfs::can_set_brightness);
    let privileged_brightness = !aura_brightness_writable
        && keyboard.is_some_and(KbdBacklightSysfs::privileged_write_approved)
        && helper_ready;
    let privileged = native_rgb_privileged || privileged_brightness;

    state.direct_writable |= direct_brightness;
    state.privileged_writable = privileged;
    state.authorization_required = privileged && authorization != "authorized";
    state.authorization = if privileged {
        // `not_checked` is intentionally retained: it means the controls are
        // editable and Apply will perform per-operation authorization.
        authorization.to_string()
    } else if state.direct_writable {
        "not_required".to_string()
    } else {
        "unavailable".to_string()
    };
    state.writable |= privileged;
    state.capabilities.writable = state.writable;
}

fn mark_native_aura_unavailable(state: &mut LightingState, reason: &str) {
    state.status = reason.to_string();
}

fn require_native_aura_rgb_write_policy() -> fdo::Result<()> {
    if rog_core::NATIVE_AURA_RGB_WRITES_ENABLED {
        Ok(())
    } else {
        Err(fdo::Error::NotSupported(
            rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON.to_string(),
        ))
    }
}

fn lighting_access_with_privilege(
    aura_brightness_writable: bool,
    keyboard: Option<&KbdBacklightSysfs>,
    status: &rog_core::PrivilegedStatus,
    authorization: &str,
) -> FeatureAvailability {
    if aura_brightness_writable {
        return FeatureAvailability::new(
            FeatureAccessState::Available,
            "Keyboard lighting is writable through the verified asusd Aura API.",
        );
    }
    let Some(keyboard) = keyboard else {
        return FeatureAvailability::new(
            FeatureAccessState::Unsupported,
            "No keyboard brightness backend was detected on this machine.",
        );
    };
    if keyboard.can_set_brightness() {
        return FeatureAvailability::new(
            FeatureAccessState::Available,
            "Keyboard backlight is directly writable through the sysfs LED backend.",
        );
    }
    if !keyboard.privileged_write_approved() {
        return FeatureAvailability::new(
            FeatureAccessState::PermissionDenied,
            "Keyboard brightness is readable, but this device is not approved for privileged writes.",
        );
    }
    if authorization == "denied" {
        return FeatureAvailability::new(
            FeatureAccessState::PermissionDenied,
            "Administrator authorization for keyboard lighting was denied.",
        );
    }
    if authorization == "unavailable" {
        return FeatureAvailability::new(
            FeatureAccessState::PermissionDenied,
            "Keyboard brightness is read-only because the privileged lighting helper is unavailable.",
        );
    }
    if lighting_helper_ready(status) {
        FeatureAvailability::new(
            FeatureAccessState::Available,
            "Administrator access required to change keyboard lighting. Authentication starts only when Apply is used.",
        )
    } else {
        FeatureAvailability::new(
            FeatureAccessState::PermissionDenied,
            "Keyboard brightness is read-only because the privileged lighting helper is unavailable.",
        )
    }
}

fn state_to_dbus(s: &AppState) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::state::CAPS.to_string(),
        ov(caps_with_control_matrix_to_dbus(s, None)),
    );
    m.insert(
        dbus_keys::state::TELEMETRY.to_string(),
        ov(telemetry_to_dbus(&s.telemetry)),
    );
    m.insert(
        dbus_keys::FAN_STATE_KEY.to_string(),
        ov(fan_state_to_dbus(&s.fan_state)),
    );
    m.insert(
        dbus_keys::FAN_CAPS_KEY.to_string(),
        ov(fan_caps_to_dbus(&s.fan_state.caps)),
    );
    m.insert(
        dbus_keys::state::WARNINGS.to_string(),
        ov(s.warnings.clone()),
    );
    m
}

fn automation_status_to_dbus(state: &SharedState) -> HashMap<String, OwnedValue> {
    let status = state
        .automation_status
        .read()
        .expect("rwlock poisoned")
        .clone();
    let mut map = HashMap::from([
        (
            dbus_keys::state::AUTOMATION_STATE.to_string(),
            ov(status.state),
        ),
        (
            dbus_keys::state::AUTOMATION_EXPLANATION.to_string(),
            ov(status.explanation),
        ),
        (
            dbus_keys::state::AUTOMATION_LAST_RESULT.to_string(),
            ov(status.last_result),
        ),
        (
            dbus_keys::state::AUTOMATION_SOURCE_FRESHNESS.to_string(),
            ov(status.source_freshness.clone()),
        ),
        (
            dbus_keys::state::AUTOMATION_RETRY_STATUS.to_string(),
            ov(status.retry_status.clone()),
        ),
    ]);
    if let Some(at_ms) = status.last_transition_ms {
        map.insert(
            dbus_keys::state::AUTOMATION_LAST_TRANSITION_MS.to_string(),
            OwnedValue::from(at_ms),
        );
    }
    if let Some(profile_id) = status.last_profile_id {
        map.insert(
            dbus_keys::state::AUTOMATION_PROFILE_ID.to_string(),
            ov(profile_id),
        );
    }
    if let Some(profile_id) = status.pending_profile_id {
        map.insert(
            dbus_keys::state::AUTOMATION_PENDING_PROFILE_ID.to_string(),
            ov(profile_id),
        );
    }
    map.extend(component_results_to_dbus(&status.component_results));
    map
}

fn component_results_to_dbus(outcomes: &[ComponentOutcome]) -> HashMap<String, OwnedValue> {
    if outcomes.is_empty() {
        return HashMap::new();
    }
    let mut map = HashMap::from([(
        dbus_keys::state::AUTOMATION_COMPONENT_RESULTS.to_string(),
        ov(outcomes
            .iter()
            .map(|outcome| {
                format!(
                    "{}: {} — {}",
                    outcome.component, outcome.state, outcome.detail
                )
            })
            .collect::<Vec<_>>()),
    )]);
    for (component, key) in [
        (
            "platform_profile",
            dbus_keys::state::AUTOMATION_COMPONENT_PLATFORM_PROFILE,
        ),
        (
            "battery_charge_limit",
            dbus_keys::state::AUTOMATION_COMPONENT_BATTERY_LIMIT,
        ),
        (
            "unsupported_profile_field",
            dbus_keys::state::AUTOMATION_COMPONENT_UNSUPPORTED,
        ),
    ] {
        if let Some(outcome) = outcomes
            .iter()
            .find(|outcome| outcome.component == component)
        {
            map.insert(
                key.to_string(),
                ov(HashMap::from([
                    ("state".to_string(), ov(outcome.state)),
                    ("detail".to_string(), ov(outcome.detail.clone())),
                ])),
            );
        }
    }
    map
}

fn daemon_info_to_dbus() -> HashMap<String, OwnedValue> {
    let info =
        rog_core::DaemonApiInfo::current(env!("CARGO_PKG_VERSION"), env!("ROG_HELPER_BUILD_ID"));
    let (api_version, package_version, build_id) = info.to_wire_fields();
    HashMap::from([
        (
            dbus_keys::daemon_info::API_VERSION.to_string(),
            OwnedValue::from(api_version),
        ),
        (
            dbus_keys::daemon_info::PACKAGE_VERSION.to_string(),
            ov(package_version),
        ),
        (dbus_keys::daemon_info::BUILD_ID.to_string(), ov(build_id)),
    ])
}

#[derive(Debug)]
struct ControlPrivilegeRow<'a> {
    operation: &'a str,
    supported: bool,
    current_backend: &'a str,
    access: &'a str,
    requires_privilege: bool,
    existing_system_daemon: &'a str,
    direct_user_write: bool,
    privileged_fallback_appropriate: bool,
    mapping_verified: bool,
    telemetry_available: bool,
    privileged_helper_ready: bool,
    authorization_state: &'a str,
    can_apply: bool,
    reason: &'a str,
    security_risk: &'a str,
    implementation_decision: &'a str,
}

fn control_privilege_row_to_dbus(row: ControlPrivilegeRow<'_>) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    map.insert("operation".to_string(), ov(row.operation.to_string()));
    map.insert("supported".to_string(), OwnedValue::from(row.supported));
    map.insert(
        "feature_supported".to_string(),
        OwnedValue::from(row.supported),
    );
    map.insert(
        "current_backend".to_string(),
        ov(row.current_backend.to_string()),
    );
    map.insert("access".to_string(), ov(row.access.to_string()));
    map.insert(
        "requires_privilege".to_string(),
        OwnedValue::from(row.requires_privilege),
    );
    map.insert(
        "existing_system_daemon".to_string(),
        ov(row.existing_system_daemon.to_string()),
    );
    map.insert(
        "direct_user_write".to_string(),
        OwnedValue::from(row.direct_user_write),
    );
    map.insert(
        "direct_writable".to_string(),
        OwnedValue::from(row.direct_user_write),
    );
    map.insert(
        "privileged_fallback_appropriate".to_string(),
        OwnedValue::from(row.privileged_fallback_appropriate),
    );
    map.insert(
        "security_risk".to_string(),
        ov(row.security_risk.to_string()),
    );
    map.insert(
        "implementation_decision".to_string(),
        ov(row.implementation_decision.to_string()),
    );
    map.insert(
        "mapping_verified".to_string(),
        OwnedValue::from(row.mapping_verified),
    );
    map.insert(
        "telemetry_available".to_string(),
        OwnedValue::from(row.telemetry_available),
    );
    map.insert(
        "privileged_helper_ready".to_string(),
        OwnedValue::from(row.privileged_helper_ready),
    );
    map.insert(
        "authorization_state".to_string(),
        ov(row.authorization_state.to_string()),
    );
    map.insert("can_apply".to_string(), OwnedValue::from(row.can_apply));
    map.insert("reason".to_string(), ov(row.reason.to_string()));
    map
}

fn control_privilege_matrix(
    state: &AppState,
    lighting: Option<&LightingDiagnostics>,
) -> Vec<HashMap<String, OwnedValue>> {
    let caps = &state.caps;
    let mut rows = Vec::new();
    for control in &state.cpu_caps.control_access {
        let supported = control.status != CpuAccessState::Unsupported;
        let access = if !supported {
            "unsupported"
        } else if control.direct_write {
            "direct"
        } else if control.status == CpuAccessState::AuthorizationDenied {
            "authorization_denied"
        } else if control.status == CpuAccessState::AuthorizationRequired {
            "authorization_required"
        } else if control.privileged_write {
            "privileged"
        } else {
            "read-only"
        };
        rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
            operation: control.kind.as_str(),
            supported,
            current_backend: "cpu-sysfs",
            access,
            requires_privilege: supported && !control.direct_write,
            existing_system_daemon: "none",
            direct_user_write: control.direct_write,
            privileged_fallback_appropriate: supported,
            mapping_verified: supported,
            telemetry_available: false,
            privileged_helper_ready: control.privileged_write,
            authorization_state: control.authorization.as_str(),
            can_apply: control.direct_write || control.privileged_write,
            reason: control.status.as_str(),
            security_risk: if control.kind == rog_core::CpuControlKind::CoreOnline {
                "high"
            } else {
                "medium"
            },
            implementation_decision: "Prefer direct validated sysfs; use typed helper fallback only for permission denial.",
        }));
    }

    let battery_access = if !caps.has_charge_limit {
        "unsupported"
    } else if caps.battery_limit_backend == "asusd" {
        "external-service"
    } else if caps.battery_limit_direct_write {
        "direct"
    } else if caps.battery_limit_privileged_write {
        match caps.battery_limit_authorization.as_str() {
            "authorized" => "authorized",
            "denied" => "authorization_denied",
            _ => "authorization_required",
        }
    } else {
        "read-only"
    };
    let fan_verified = state
        .fan_state
        .fans
        .iter()
        .any(|fan| fan.pwm_endpoint_verified);
    let fan_telemetry_available = state
        .telemetry
        .fan_rows
        .iter()
        .any(|fan| fan.telemetry_available && fan.freshness == "fresh" && fan.rpm.is_some());
    let all_fan_mappings_verified = !state.fan_state.fans.is_empty()
        && state
            .fan_state
            .fans
            .iter()
            .all(|fan| fan.mapping_confidence == rog_core::FanMappingConfidence::HardwareLabel);
    rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
        operation: "battery_charge_limit",
        supported: caps.has_charge_limit,
        current_backend: &caps.battery_limit_backend,
        access: battery_access,
        requires_privilege: caps.has_charge_limit
            && caps.battery_limit_backend == "power_supply_sysfs"
            && !caps.battery_limit_direct_write,
        existing_system_daemon: if caps.battery_limit_backend == "asusd" {
            "asusd"
        } else {
            "none"
        },
        direct_user_write: caps.battery_limit_direct_write,
        privileged_fallback_appropriate: caps.battery_limit_backend == "power_supply_sysfs",
        mapping_verified: caps.has_charge_limit
            && matches!(
                caps.battery_limit_backend.as_str(),
                "asusd" | "power_supply_sysfs"
            ),
        telemetry_available: false,
        privileged_helper_ready: caps.battery_limit_privileged_write,
        authorization_state: if caps.battery_limit_backend == "asusd" {
            "external_service"
        } else {
            &caps.battery_limit_authorization
        },
        can_apply: caps.has_charge_limit
            && (caps.battery_limit_backend == "asusd"
                || caps.battery_limit_direct_write
                || caps.battery_limit_privileged_write),
        reason: battery_access,
        security_risk: "medium",
        implementation_decision: "Prefer asusd; otherwise use only the documented, detected power-supply threshold with validation and readback.",
    }));

    rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
        operation: "gpu_mode",
        supported: caps.has_gpu_modes,
        current_backend: &caps.gpu_backend,
        access: if caps.has_gpu_modes {
            "external-service"
        } else {
            "unsupported"
        },
        requires_privilege: caps.has_gpu_modes,
        existing_system_daemon: "supergfxd",
        direct_user_write: false,
        privileged_fallback_appropriate: false,
        mapping_verified: caps.has_gpu_modes,
        telemetry_available: false,
        privileged_helper_ready: false,
        authorization_state: if caps.has_gpu_modes {
            "external_service"
        } else {
            "unavailable"
        },
        can_apply: caps.has_gpu_modes && !caps.gpu_switch_state.blocks_new_switch(),
        reason: if caps.has_gpu_modes {
            caps.gpu_switch_state.as_str()
        } else {
            "unsupported"
        },
        security_risk: "high",
        implementation_decision:
            "Keep supergfxd authoritative; never add direct PCI, module, ACPI, or GPU-mode writes.",
    }));
    rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
        operation: "performance_profile",
        supported: caps.has_profiles,
        current_backend: if caps.has_profiles { "asusd" } else { "none" },
        access: if caps.has_profiles {
            "external-service"
        } else {
            "unsupported"
        },
        requires_privilege: caps.has_profiles,
        existing_system_daemon: "asusd",
        direct_user_write: false,
        privileged_fallback_appropriate: false,
        mapping_verified: caps.has_profiles,
        telemetry_available: false,
        privileged_helper_ready: false,
        authorization_state: if caps.has_profiles {
            "external_service"
        } else {
            "unavailable"
        },
        can_apply: caps.has_profiles,
        reason: if caps.has_profiles {
            "external_service"
        } else {
            "unsupported"
        },
        security_risk: "medium",
        implementation_decision: "Keep asusd authoritative; no root-helper fallback.",
    }));
    let keyboard_direct = lighting.is_some_and(|value| value.keyboard_backlight_direct_writable);
    let keyboard_helper = lighting.is_some_and(|value| {
        value.keyboard_backlight_privileged_writable
            && value.helper_compatible
            && value.helper_lighting_category_available
            && value.polkit_available
    });
    let keyboard_can_apply = lighting.is_some_and(|value| value.keyboard_backlight_writable);
    let keyboard_authorization = lighting
        .map(|value| value.keyboard_backlight_authorization.as_str())
        .unwrap_or("unavailable");
    rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
        operation: "keyboard_brightness",
        supported: caps.has_kbd_backlight,
        current_backend: "asusd-or-approved-led-sysfs",
        access: if !caps.has_kbd_backlight {
            "unsupported"
        } else if caps.kbd_backlight_access.status == FeatureAccessState::Available {
            "available"
        } else {
            "read-only"
        },
        requires_privilege: caps.has_kbd_backlight,
        existing_system_daemon: "asusd-when-available",
        direct_user_write: keyboard_direct,
        privileged_fallback_appropriate: caps.has_kbd_backlight,
        mapping_verified: caps.has_kbd_backlight,
        telemetry_available: lighting.is_some_and(|value| value.keyboard_backlight_readable),
        privileged_helper_ready: keyboard_helper,
        authorization_state: keyboard_authorization,
        can_apply: keyboard_can_apply,
        reason: if !caps.has_kbd_backlight {
            "unsupported"
        } else if keyboard_direct {
            "direct_access"
        } else if keyboard_helper {
            "authorization_required"
        } else {
            "helper_unavailable"
        },
        security_risk: "low",
        implementation_decision: "Prefer verified asusd API, then user-writable LED sysfs, then approved ASUS LED helper fallback.",
    }));
    let native_aura = caps.lighting_backend == "native-aura-hid";
    let aura_write_ready =
        lighting.is_some_and(|value| value.native_write_readiness == "ready_for_supervised_write");
    let aura_helper_ready = lighting.is_some_and(|value| {
        value.helper_compatible
            && value.helper_lighting_category_available
            && value.polkit_available
            && value.aura_alias_present
            && value.aura_alias_matches_selected_device
    });
    let aura_mapping_verified = lighting.is_some_and(|value| {
        value
            .native_aura_hid_devices
            .iter()
            .filter(|device| device.supported)
            .count()
            == 1
    });
    rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
        operation: "aura_rgb_and_modes",
        supported: caps.has_aura,
        current_backend: if caps.has_aura {
            &caps.lighting_backend
        } else {
            "none"
        },
        access: if native_aura && aura_write_ready {
            "authorization_required"
        } else if native_aura {
            "unavailable"
        } else if caps.has_aura {
            "external-service"
        } else {
            "unsupported"
        },
        requires_privilege: caps.has_aura,
        existing_system_daemon: if native_aura { "none" } else { "asusd" },
        direct_user_write: false,
        privileged_fallback_appropriate: native_aura,
        mapping_verified: if native_aura {
            aura_mapping_verified
        } else {
            caps.has_aura
        },
        telemetry_available: false,
        privileged_helper_ready: native_aura && aura_helper_ready,
        authorization_state: if native_aura && aura_write_ready {
            "required"
        } else if native_aura {
            "unavailable"
        } else if caps.has_aura && !native_aura {
            "external_service"
        } else {
            "unavailable"
        },
        can_apply: if native_aura {
            aura_write_ready
        } else {
            caps.has_aura
        },
        reason: if native_aura {
            lighting
                .map(|value| value.native_write_readiness.as_str())
                .unwrap_or("readiness_not_evaluated")
        } else if caps.has_aura {
            "external_service"
        } else {
            "unsupported"
        },
        security_risk: "high",
        implementation_decision:
            "Use only verified asusd contracts; no generic root USB/HID or raw hardware API.",
    }));

    let fan_direct = state.fan_state.fans.iter().any(|fan| fan.direct_write);
    let fan_privileged = state.fan_state.fans.iter().any(|fan| fan.privileged_write);
    let fan_access = if state
        .fan_state
        .fans
        .iter()
        .any(|fan| fan.access_state == "authorization_denied")
    {
        "authorization_denied"
    } else if state
        .fan_state
        .fans
        .iter()
        .any(|fan| fan.access_state == "authorization_required")
    {
        "authorization_required"
    } else if state
        .fan_state
        .fans
        .iter()
        .any(|fan| fan.access_state == "curve_control_available")
    {
        "authorized"
    } else if fan_direct {
        "direct"
    } else if fan_privileged {
        "privileged"
    } else {
        "read-only"
    };
    rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
        operation: "fan_rpm_telemetry",
        supported: caps.has_fan_reading,
        current_backend: &caps.fan_backend,
        access: if caps.has_fan_reading {
            "read-only"
        } else {
            "unsupported"
        },
        requires_privilege: false,
        existing_system_daemon: "none",
        direct_user_write: false,
        privileged_fallback_appropriate: false,
        mapping_verified: all_fan_mappings_verified,
        telemetry_available: fan_telemetry_available,
        privileged_helper_ready: false,
        authorization_state: "not_applicable",
        can_apply: false,
        reason: if !caps.has_fan_reading {
            "unsupported"
        } else if fan_telemetry_available {
            "fresh_numeric"
        } else {
            "telemetry_unavailable"
        },
        security_risk: "low",
        implementation_decision: "Telemetry remains unprivileged.",
    }));
    for (operation, supported) in [
        (
            "fan_auto",
            state.fan_state.fans.iter().any(|fan| fan.supports_auto),
        ),
        ("fan_curve", caps.has_fan_curves),
        ("fan_manual_percent", caps.has_fan_manual_percent),
        ("fan_rpm_target", caps.has_fan_manual_rpm_target),
        ("fan_sync", caps.has_fan_sync_control),
        ("fan_boost", caps.has_fan_boost),
    ] {
        rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
            operation,
            supported,
            current_backend: &caps.fan_backend,
            access: if !supported {
                "unsupported"
            } else {
                fan_access
            },
            requires_privilege: supported && !fan_direct && fan_privileged,
            existing_system_daemon: "none",
            direct_user_write: supported && fan_direct,
            privileged_fallback_appropriate: supported && fan_verified,
            mapping_verified: supported && fan_verified,
            telemetry_available: false,
            privileged_helper_ready: supported && fan_privileged,
            authorization_state: match fan_access {
                "direct" => "not_required",
                "authorized" => "authorized",
                "authorization_required" | "privileged" => "required",
                "authorization_denied" => "denied",
                _ => "unavailable",
            },
            can_apply: supported && (fan_direct || fan_privileged),
            reason: if supported { fan_access } else { "unsupported" },
            security_risk: "high",
            implementation_decision: "Allow only verified ASUS WMI fan interfaces; reject generic PWM guesses and retain firmware Auto restoration.",
        }));
    }
    for (operation, decision) in [
        (
            "user_configuration",
            "Write only the per-user configuration with atomic replacement; no helper.",
        ),
        (
            "user_autostart_integration",
            "Write only user-session integration files; no helper.",
        ),
    ] {
        rows.push(control_privilege_row_to_dbus(ControlPrivilegeRow {
            operation,
            supported: true,
            current_backend: "user-session-filesystem",
            access: "direct",
            requires_privilege: false,
            existing_system_daemon: "none",
            direct_user_write: true,
            privileged_fallback_appropriate: false,
            mapping_verified: true,
            telemetry_available: false,
            privileged_helper_ready: false,
            authorization_state: "not_required",
            can_apply: true,
            reason: "direct_access",
            security_risk: "low",
            implementation_decision: decision,
        }));
    }
    rows
}

fn caps_with_control_matrix_to_dbus(
    state: &AppState,
    lighting: Option<&LightingDiagnostics>,
) -> HashMap<String, OwnedValue> {
    let mut map = caps_to_dbus(&state.caps);
    map.insert(
        dbus_keys::caps::CONTROL_PRIVILEGE_MATRIX.to_string(),
        ov(control_privilege_matrix(state, lighting)),
    );
    map
}

fn caps_to_dbus(c: &DeviceCaps) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::caps::HAS_PROFILES.to_string(),
        OwnedValue::from(c.has_profiles),
    );
    m.insert(
        dbus_keys::caps::HAS_FAN_CURVES.to_string(),
        OwnedValue::from(c.has_fan_curves),
    );
    m.insert(
        dbus_keys::caps::HAS_FAN_READING.to_string(),
        OwnedValue::from(c.has_fan_reading),
    );
    m.insert(
        dbus_keys::caps::HAS_CHARGE_LIMIT.to_string(),
        OwnedValue::from(c.has_charge_limit),
    );
    m.insert(
        dbus_keys::caps::HAS_GPU_MODES.to_string(),
        OwnedValue::from(c.has_gpu_modes),
    );
    m.insert(
        dbus_keys::caps::HAS_AURA.to_string(),
        OwnedValue::from(c.has_aura),
    );
    m.insert(
        dbus_keys::caps::HAS_KBD_BACKLIGHT.to_string(),
        OwnedValue::from(c.has_kbd_backlight),
    );
    m.insert(
        dbus_keys::caps::HAS_FAN_MANUAL_PERCENT.to_string(),
        OwnedValue::from(c.has_fan_manual_percent),
    );
    m.insert(
        dbus_keys::caps::HAS_FAN_MANUAL_RPM_TARGET.to_string(),
        OwnedValue::from(c.has_fan_manual_rpm_target),
    );
    m.insert(
        dbus_keys::caps::HAS_INDIVIDUAL_FAN_CONTROL.to_string(),
        OwnedValue::from(c.has_individual_fan_control),
    );
    m.insert(
        dbus_keys::caps::HAS_FAN_SYNC_CONTROL.to_string(),
        OwnedValue::from(c.has_fan_sync_control),
    );
    m.insert(
        dbus_keys::caps::HAS_FAN_BOOST.to_string(),
        OwnedValue::from(c.has_fan_boost),
    );
    m.insert(
        dbus_keys::caps::FAN_COUNT.to_string(),
        OwnedValue::from(c.fan_count as u64),
    );
    m.insert(
        dbus_keys::caps::FAN_BACKEND.to_string(),
        ov(c.fan_backend.clone()),
    );
    m.insert(
        dbus_keys::caps::LIGHTING_BACKEND.to_string(),
        ov(c.lighting_backend.clone()),
    );
    m.insert(
        dbus_keys::caps::GPU_BACKEND.to_string(),
        ov(c.gpu_backend.clone()),
    );
    m.insert(
        dbus_keys::caps::BATTERY_LIMIT_BACKEND.to_string(),
        ov(c.battery_limit_backend.clone()),
    );
    m.insert(
        dbus_keys::caps::BATTERY_LIMIT_DIRECT_WRITE.to_string(),
        OwnedValue::from(c.battery_limit_direct_write),
    );
    m.insert(
        dbus_keys::caps::BATTERY_LIMIT_PRIVILEGED_WRITE.to_string(),
        OwnedValue::from(c.battery_limit_privileged_write),
    );
    m.insert(
        dbus_keys::caps::BATTERY_LIMIT_AUTHORIZATION.to_string(),
        ov(c.battery_limit_authorization.clone()),
    );
    m.insert(
        dbus_keys::caps::GPU_SUPPORTED_MODES.to_string(),
        ov(c.gpu_supported_modes.clone()),
    );
    m.insert(
        dbus_keys::caps::GPU_EXTERNAL_AUTHORIZATION.to_string(),
        ov(c.gpu_external_authorization.clone()),
    );
    m.insert(
        dbus_keys::caps::GPU_SWITCH_STATE.to_string(),
        ov(c.gpu_switch_state.as_str().to_string()),
    );
    m.insert(
        dbus_keys::caps::GPU_SWITCH_HINT.to_string(),
        ov(c.gpu_switch_hint.clone()),
    );
    m.insert(
        dbus_keys::caps::REQUIRES_LOGOUT_FOR_GPU_SWITCH.to_string(),
        OwnedValue::from(c.requires_logout_for_gpu_switch),
    );
    m.insert(
        dbus_keys::caps::REQUIRES_REBOOT_FOR_GPU_SWITCH.to_string(),
        OwnedValue::from(c.requires_reboot_for_gpu_switch),
    );
    m.insert(
        dbus_keys::caps::ENDPOINTS.to_string(),
        ov(c.endpoints.clone()),
    );
    m.insert(dbus_keys::caps::NOTES.to_string(), ov(c.notes.clone()));
    insert_feature_access_to_dbus(&mut m, dbus_keys::PROFILE_ACCESS_PREFIX, &c.profile_access);
    insert_feature_access_to_dbus(
        &mut m,
        dbus_keys::CHARGE_LIMIT_ACCESS_PREFIX,
        &c.charge_limit_access,
    );
    insert_feature_access_to_dbus(
        &mut m,
        dbus_keys::GPU_MODE_ACCESS_PREFIX,
        &c.gpu_mode_access,
    );
    insert_feature_access_to_dbus(
        &mut m,
        dbus_keys::KBD_BACKLIGHT_ACCESS_PREFIX,
        &c.kbd_backlight_access,
    );
    m
}

fn apply_fan_caps_to_device_caps(caps: &mut DeviceCaps, fan_caps: &FanCaps) {
    caps.has_fan_reading = fan_caps.has_fan_reading;
    caps.has_fan_curves = fan_caps.has_fan_curves;
    caps.has_fan_manual_percent = fan_caps.has_fan_manual_percent;
    caps.has_fan_manual_rpm_target = fan_caps.has_fan_manual_rpm_target;
    caps.has_individual_fan_control = fan_caps.has_individual_fan_control;
    caps.has_fan_sync_control = fan_caps.has_fan_sync_control;
    caps.has_fan_boost = fan_caps.has_fan_boost;
    caps.fan_count = fan_caps.fan_count;
    caps.fan_backend = fan_caps.fan_backend.clone();
}

fn apply_battery_privilege_to_caps(caps: &mut DeviceCaps, status: &rog_core::PrivilegedStatus) {
    if caps.battery_limit_backend != "power_supply_sysfs" || caps.battery_limit_direct_write {
        return;
    }
    let helper_ready = status.privileged_helper_reachable
        && status.privileged_helper_compatible
        && status.polkit_available
        && status
            .privileged_categories_available
            .contains(&rog_core::PrivilegedCategory::Battery);
    caps.battery_limit_privileged_write = helper_ready;
    caps.battery_limit_authorization = if helper_ready {
        match caps.battery_limit_authorization.as_str() {
            "authorized" => "authorized",
            "denied" => "denied",
            _ => "required",
        }
    } else {
        "unavailable"
    }
    .to_string();
    caps.charge_limit_access = if helper_ready {
        let denied = caps.battery_limit_authorization == "denied";
        FeatureAvailability::new(
            FeatureAccessState::Available,
            if denied {
                "Administrator authorization was denied. Apply to retry the battery charge-limit operation."
            } else {
                "Administrator access is required to change the battery charge limit. Authentication starts only when Apply is used."
            },
        )
    } else {
        FeatureAvailability::new(
            FeatureAccessState::PermissionDenied,
            "Battery charge-limit control is read-only because the privileged battery helper is unavailable.",
        )
    };
}

fn apply_fan_privilege_to_state(
    state: &mut FanState,
    status: &rog_core::PrivilegedStatus,
    authorization: &str,
) {
    let helper_ready = status.privileged_helper_reachable
        && status.privileged_helper_compatible
        && status.polkit_available
        && status
            .privileged_categories_available
            .contains(&rog_core::PrivilegedCategory::Fans);
    for fan in &mut state.fans {
        fan.fan_write_policy.helper_ready = helper_ready;
        if !fan.pwm_endpoint_verified
            || (!fan.supports_curve
                && !fan.supports_auto
                && !fan.fan_write_policy.abi_detected
                && !fan.fan_write_policy.recovery_available)
        {
            continue;
        }
        if fan.fan_write_policy.state != rog_core::FanWriteSupportState::VerifiedWrite {
            fan.controllable = false;
            fan.privileged_write = false;
            fan.authorization = "not_applicable".to_string();
            fan.access_state = match &fan.fan_write_policy.state {
                rog_core::FanWriteSupportState::Unverified => "unverified",
                rog_core::FanWriteSupportState::Unsupported => "unsupported",
                rog_core::FanWriteSupportState::ReadOnly => "read_only",
                rog_core::FanWriteSupportState::VerifiedWrite => "unsafe_read_only",
            }
            .to_string();
            continue;
        }
        if fan.direct_write {
            fan.fan_write_policy.custom_curve_authorized = true;
            fan.controllable = true;
            fan.privileged_write = false;
            fan.authorization = "not_required".to_string();
            fan.access_state = "direct".to_string();
        } else if helper_ready {
            fan.fan_write_policy.custom_curve_authorized = true;
            fan.controllable = true;
            fan.privileged_write = true;
            fan.authorization = authorization.to_string();
            fan.access_state = match authorization {
                "denied" => "authorization_denied",
                "authorized" => "curve_control_available",
                _ => "authorization_required",
            }
            .to_string();
        } else {
            fan.fan_write_policy.custom_curve_authorized = false;
            fan.controllable = false;
            fan.privileged_write = false;
            fan.authorization = "unavailable".to_string();
            fan.access_state =
                if !status.privileged_helper_installed || !status.privileged_helper_reachable {
                    "helper_missing"
                } else {
                    "unsafe_read_only"
                }
                .to_string();
        }
    }
    state.caps = FanCaps::from_fans(&state.fans);
}

fn fan_caps_to_dbus(c: &FanCaps) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        "has_fan_reading".to_string(),
        OwnedValue::from(c.has_fan_reading),
    );
    m.insert(
        "has_fan_curves".to_string(),
        OwnedValue::from(c.has_fan_curves),
    );
    m.insert(
        "fan_curve_readable".to_string(),
        OwnedValue::from(c.fan_curve_readable),
    );
    m.insert(
        "fan_curve_writable".to_string(),
        OwnedValue::from(c.fan_curve_writable),
    );
    insert_fan_write_policy(&mut m, &c.fan_write_policy);
    m.insert(
        "has_fan_manual_percent".to_string(),
        OwnedValue::from(c.has_fan_manual_percent),
    );
    m.insert(
        "has_fan_manual_rpm_target".to_string(),
        OwnedValue::from(c.has_fan_manual_rpm_target),
    );
    m.insert(
        "has_individual_fan_control".to_string(),
        OwnedValue::from(c.has_individual_fan_control),
    );
    m.insert(
        "has_fan_sync_control".to_string(),
        OwnedValue::from(c.has_fan_sync_control),
    );
    m.insert(
        "has_fan_boost".to_string(),
        OwnedValue::from(c.has_fan_boost),
    );
    m.insert(
        "fan_count".to_string(),
        OwnedValue::from(c.fan_count as u64),
    );
    m.insert("fan_backend".to_string(), ov(c.fan_backend.clone()));
    m.insert(
        "fan_mapping_confidence".to_string(),
        ov(c.fan_mapping_confidence.as_str().to_string()),
    );
    m.insert("endpoints".to_string(), ov(c.endpoints.clone()));
    m.insert("notes".to_string(), ov(c.notes.clone()));
    m.insert("warnings".to_string(), ov(c.warnings.clone()));
    m
}

fn fan_state_to_dbus(s: &FanState) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::FAN_CAPS_KEY.to_string(),
        ov(fan_caps_to_dbus(&s.caps)),
    );
    m.insert(
        dbus_keys::FAN_INFOS_KEY.to_string(),
        ov(s.fans.iter().map(fan_info_to_dbus).collect::<Vec<_>>()),
    );
    m.insert("mode".to_string(), ov(s.mode.as_str().to_string()));
    m.insert("sync_enabled".to_string(), OwnedValue::from(s.sync_enabled));
    if let Some(status) = &s.guardian_status {
        m.insert(
            dbus_keys::fan_guardian::AVAILABLE.to_string(),
            OwnedValue::from(status.available),
        );
        m.insert(
            dbus_keys::fan_guardian::STATE.to_string(),
            ov(status.state.clone()),
        );
        m.insert(
            dbus_keys::fan_guardian::RECOVERY_ARMED.to_string(),
            OwnedValue::from(status.recovery_armed),
        );
        m.insert(
            dbus_keys::fan_guardian::RECOVERY_ATTEMPTS.to_string(),
            OwnedValue::from(u64::from(status.recovery_attempts)),
        );
        m.insert(
            dbus_keys::fan_guardian::LAST_RECOVERY_RESULT.to_string(),
            ov(status.last_recovery_result.clone()),
        );
    }
    if let Some(last_action) = &s.last_action {
        m.insert("last_action".to_string(), ov(last_action.clone()));
    }
    if let Some(fan_id) = &s.active_boost_fan_id {
        m.insert("active_boost_fan_id".to_string(), ov(fan_id.clone()));
    }
    if let Some(until) = s.active_boost_until_ms {
        m.insert("active_boost_until_ms".to_string(), OwnedValue::from(until));
    }
    if let Some(summary) = &s.active_curve_summary {
        m.insert("active_curve_summary".to_string(), ov(summary.clone()));
    }
    m.insert("warnings".to_string(), ov(s.warnings.clone()));
    m
}

fn fan_info_to_dbus(fan: &FanInfo) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(dbus_keys::FAN_INFO_ID_KEY.to_string(), ov(fan.id.clone()));
    m.insert(
        dbus_keys::FAN_INFO_INDEX_KEY.to_string(),
        OwnedValue::from(fan.index as u64),
    );
    m.insert(
        dbus_keys::FAN_INFO_LABEL_KEY.to_string(),
        ov(fan.label.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_MAPPING_CONFIDENCE_KEY.to_string(),
        ov(fan.mapping_confidence.as_str().to_string()),
    );
    if let Some(v) = fan.current_rpm {
        m.insert(
            dbus_keys::FAN_INFO_CURRENT_RPM_KEY.to_string(),
            OwnedValue::from(v as u64),
        );
    }
    m.insert(
        dbus_keys::FAN_INFO_TELEMETRY_SOURCE_KEY.to_string(),
        ov(fan.telemetry_source.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_SAMPLED_AT_MS_KEY.to_string(),
        OwnedValue::from(fan.sampled_at_ms),
    );
    m.insert(
        dbus_keys::FAN_INFO_FRESHNESS_KEY.to_string(),
        ov(fan.freshness.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_TELEMETRY_REASON_KEY.to_string(),
        ov(fan.telemetry_reason.clone()),
    );
    if let Some(v) = fan.min_rpm {
        m.insert(
            dbus_keys::FAN_INFO_MIN_RPM_KEY.to_string(),
            OwnedValue::from(v as u64),
        );
    }
    if let Some(v) = fan.max_rpm {
        m.insert(
            dbus_keys::FAN_INFO_MAX_RPM_KEY.to_string(),
            OwnedValue::from(v as u64),
        );
    }
    if let Some(v) = fan.current_percent {
        m.insert(
            dbus_keys::FAN_INFO_CURRENT_PERCENT_KEY.to_string(),
            OwnedValue::from(v as u64),
        );
    }
    m.insert(
        dbus_keys::FAN_INFO_RPM_READABLE_KEY.to_string(),
        OwnedValue::from(fan.rpm_readable),
    );
    m.insert(
        dbus_keys::FAN_INFO_PWM_ENDPOINT_VERIFIED_KEY.to_string(),
        OwnedValue::from(fan.pwm_endpoint_verified),
    );
    m.insert(
        dbus_keys::FAN_INFO_DIRECT_WRITE_KEY.to_string(),
        OwnedValue::from(fan.direct_write),
    );
    m.insert(
        dbus_keys::FAN_INFO_PRIVILEGED_WRITE_KEY.to_string(),
        OwnedValue::from(fan.privileged_write),
    );
    m.insert(
        dbus_keys::FAN_INFO_AUTHORIZATION_KEY.to_string(),
        ov(fan.authorization.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_ACCESS_STATE_KEY.to_string(),
        ov(fan.access_state.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_CONTROLLABLE_KEY.to_string(),
        OwnedValue::from(fan.controllable),
    );
    m.insert(
        dbus_keys::FAN_INFO_SUPPORTS_MANUAL_PERCENT_KEY.to_string(),
        OwnedValue::from(fan.supports_manual_percent),
    );
    m.insert(
        dbus_keys::FAN_INFO_SUPPORTS_MANUAL_RPM_TARGET_KEY.to_string(),
        OwnedValue::from(fan.supports_manual_rpm_target),
    );
    m.insert(
        dbus_keys::FAN_INFO_SUPPORTS_CURVE_KEY.to_string(),
        OwnedValue::from(fan.supports_curve),
    );
    m.insert(
        dbus_keys::FAN_INFO_SUPPORTS_AUTO_KEY.to_string(),
        OwnedValue::from(fan.supports_auto),
    );
    m.insert(
        dbus_keys::fan_caps::FAN_CURVE_READABLE.to_string(),
        OwnedValue::from(fan.fan_write_policy.curve_readable),
    );
    insert_fan_write_policy(&mut m, &fan.fan_write_policy);
    if let Some(readback) = &fan.curve_readback {
        m.insert(
            dbus_keys::FAN_INFO_CURVE_READBACK_KEY.to_string(),
            ov(fan_curve_readback_to_dbus(readback)),
        );
    }
    m.insert(
        dbus_keys::FAN_INFO_ROLLBACK_AVAILABLE_KEY.to_string(),
        OwnedValue::from(fan.rollback_available),
    );
    m.insert(
        dbus_keys::FAN_INFO_BACKEND_KEY.to_string(),
        ov(fan.backend.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_ENDPOINTS_KEY.to_string(),
        ov(fan.endpoints.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_NOTES_KEY.to_string(),
        ov(fan.notes.clone()),
    );
    m.insert(
        dbus_keys::FAN_INFO_WARNINGS_KEY.to_string(),
        ov(fan.warnings.clone()),
    );
    m
}

fn insert_fan_write_policy(
    map: &mut HashMap<String, OwnedValue>,
    policy: &rog_core::FanWritePolicyDecision,
) {
    use dbus_keys::fan_caps as keys;
    map.insert(
        keys::CURVE_ABI_DETECTED.to_string(),
        OwnedValue::from(policy.abi_detected),
    );
    map.insert(
        keys::BACKEND_WRITABLE.to_string(),
        OwnedValue::from(policy.backend_writable),
    );
    map.insert(
        keys::HELPER_READY.to_string(),
        OwnedValue::from(policy.helper_ready),
    );
    map.insert(
        keys::PHYSICAL_VALIDATION_RECORDED.to_string(),
        OwnedValue::from(policy.physical_validation_recorded),
    );
    map.insert(
        keys::CUSTOM_CURVE_AUTHORIZED.to_string(),
        OwnedValue::from(policy.custom_curve_authorized),
    );
    map.insert(
        keys::RECOVERY_AVAILABLE.to_string(),
        OwnedValue::from(policy.recovery_available),
    );
    for (key, value) in [
        (keys::MINIMUM_DUTY_PERCENT, policy.minimum_duty_percent),
        (keys::MINIMUM_TEMPERATURE_C, policy.minimum_temperature_c),
        (keys::MAXIMUM_TEMPERATURE_C, policy.maximum_temperature_c),
        (keys::HIGH_TEMPERATURE_C, policy.high_temperature_c),
        (
            keys::HIGH_TEMPERATURE_MINIMUM_DUTY_PERCENT,
            policy.high_temperature_minimum_duty_percent,
        ),
        (keys::TERMINAL_TEMPERATURE_C, policy.terminal_temperature_c),
        (keys::TERMINAL_DUTY_PERCENT, policy.terminal_duty_percent),
        (
            keys::SENSOR_MINIMUM_TEMPERATURE_C,
            policy.sensor_minimum_temperature_c,
        ),
    ] {
        if let Some(value) = value {
            map.insert(key.to_string(), OwnedValue::from(u64::from(value)));
        }
    }
    if let Some(sensor_id) = policy.temperature_sensor_id.as_deref() {
        map.insert(
            keys::TEMPERATURE_SENSOR_ID.to_string(),
            ov(sensor_id.to_string()),
        );
    }
    if let Some(minimum_rpm) = policy.minimum_active_rpm {
        map.insert(
            keys::MINIMUM_ACTIVE_RPM.to_string(),
            OwnedValue::from(u64::from(minimum_rpm)),
        );
    }
    map.insert(
        keys::WRITE_SUPPORT_STATE.to_string(),
        ov(policy.state.as_str().to_string()),
    );
    map.insert(
        keys::WRITE_SUPPORT_REASON.to_string(),
        ov(policy.reason.clone()),
    );
    map.insert(
        keys::WRITE_SUPPORT_EXPLANATION.to_string(),
        ov(policy.explanation.clone()),
    );
}

fn fan_curve_readback_to_dbus(
    readback: &rog_core::FanCurveReadback,
) -> HashMap<String, OwnedValue> {
    let points = readback
        .curve
        .points
        .iter()
        .map(|point| {
            let mut row = HashMap::new();
            row.insert(
                dbus_keys::fan_curves::TEMP_C.to_string(),
                OwnedValue::from(u64::from(point.temp_c)),
            );
            row.insert(
                dbus_keys::fan_curves::SPEED_PERCENT.to_string(),
                OwnedValue::from(u64::from(point.duty_percent)),
            );
            row
        })
        .collect::<Vec<_>>();
    let mut map = HashMap::new();
    map.insert(
        dbus_keys::fan_curves::SOURCE.to_string(),
        ov("backend_current".to_string()),
    );
    map.insert(
        dbus_keys::fan_curves::ENABLE_MODE.to_string(),
        OwnedValue::from(u64::from(readback.enable_mode)),
    );
    map.insert(
        dbus_keys::fan_curves::RAW_PWM.to_string(),
        ov(readback.raw_pwm.clone()),
    );
    map.insert(dbus_keys::fan_curves::POINTS.to_string(), ov(points));
    map
}

fn insert_feature_access_to_dbus(
    map: &mut HashMap<String, OwnedValue>,
    prefix: &str,
    access: &FeatureAvailability,
) {
    map.insert(
        dbus_keys::feature_access_status_key(prefix),
        ov(access.status.as_str().to_string()),
    );
    map.insert(
        dbus_keys::feature_access_reason_key(prefix),
        ov(access.reason.clone()),
    );
}

fn cpu_caps_to_dbus(c: &CpuCaps) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::cpu_caps::HAS_CPUFREQ.to_string(),
        OwnedValue::from(c.has_cpufreq),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_EPP.to_string(),
        OwnedValue::from(c.has_epp),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_BOOST_TOGGLE.to_string(),
        OwnedValue::from(c.has_boost_toggle),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_PACKAGE_POWER.to_string(),
        OwnedValue::from(c.has_package_power),
    );
    m.insert(
        dbus_keys::cpu_caps::POLICY_WRITABLE.to_string(),
        OwnedValue::from(c.policy_writable),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_MIN_FREQ_LIMIT.to_string(),
        OwnedValue::from(c.has_min_freq_limit),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_MAX_FREQ_LIMIT.to_string(),
        OwnedValue::from(c.has_max_freq_limit),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_GOVERNOR.to_string(),
        OwnedValue::from(c.has_governor),
    );
    m.insert(
        dbus_keys::cpu_caps::HAS_CORE_ONLINE.to_string(),
        OwnedValue::from(c.has_core_online),
    );
    if let Some(v) = &c.scaling_driver {
        m.insert(
            dbus_keys::cpu_caps::SCALING_DRIVER.to_string(),
            ov(v.clone()),
        );
    }
    m.insert(
        dbus_keys::cpu_caps::CPU_COUNT.to_string(),
        OwnedValue::from(c.cpu_count as u64),
    );
    m.insert(
        dbus_keys::cpu_caps::THREAD_COUNT.to_string(),
        OwnedValue::from(c.thread_count as u64),
    );
    m.insert(
        dbus_keys::cpu_caps::GOVERNOR_CHOICES.to_string(),
        ov(c.governor_choices.clone()),
    );
    m.insert(
        dbus_keys::cpu_caps::EPP_CHOICES.to_string(),
        ov(c.epp_choices.clone()),
    );
    m.insert(
        dbus_keys::cpu_caps::SYSFS_PATHS.to_string(),
        ov(c.sysfs_paths.clone()),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_ACCESS_KEY.to_string(),
        ov(c.control_access
            .iter()
            .map(cpu_control_access_to_dbus)
            .collect::<Vec<_>>()),
    );
    m
}

fn cpu_control_access_to_dbus(control: &CpuControlAccess) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::CPU_CONTROL_KIND_KEY.to_string(),
        ov(control.kind.as_str().to_string()),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_STATUS_KEY.to_string(),
        ov(control.status.as_str().to_string()),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_REASON_KEY.to_string(),
        ov(control.reason.clone()),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_DIRECT_WRITE_KEY.to_string(),
        OwnedValue::from(control.direct_write),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_PRIVILEGED_WRITE_KEY.to_string(),
        OwnedValue::from(control.privileged_write),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_AUTHORIZATION_KEY.to_string(),
        ov(control.authorization.as_str().to_string()),
    );
    m.insert(
        dbus_keys::CPU_CONTROL_PATHS_KEY.to_string(),
        ov(control
            .paths
            .iter()
            .map(cpu_path_access_to_dbus)
            .collect::<Vec<_>>()),
    );
    m
}

fn setup_status_to_dbus(status: &SetupStatus) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    map.insert(
        "checked_at_ms".to_string(),
        OwnedValue::from(status.checked_at_ms),
    );
    map.insert(
        dbus_keys::SETUP_DEPENDENCIES_KEY.to_string(),
        ov(status
            .dependencies
            .iter()
            .map(setup_dependency_to_dbus)
            .collect::<Vec<_>>()),
    );
    map.insert(
        dbus_keys::SETUP_PERMISSIONS_KEY.to_string(),
        ov(status
            .permissions
            .iter()
            .map(setup_permission_to_dbus)
            .collect::<Vec<_>>()),
    );
    map.insert(
        dbus_keys::SETUP_ISSUES_KEY.to_string(),
        ov(status
            .issues
            .iter()
            .map(setup_issue_to_dbus)
            .collect::<Vec<_>>()),
    );
    map
}

fn setup_dependency_to_dbus(status: &DependencyStatus) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    map.insert(
        dbus_keys::SETUP_KIND_KEY.to_string(),
        ov(status.kind.as_str().to_string()),
    );
    map.insert(
        dbus_keys::SETUP_STATE_KEY.to_string(),
        ov(status.state.as_str().to_string()),
    );
    map.insert(
        dbus_keys::SETUP_SUMMARY_KEY.to_string(),
        ov(status.summary.clone()),
    );
    map.insert(
        dbus_keys::SETUP_REQUIRED_FOR_KEY.to_string(),
        ov(status.required_for.clone()),
    );
    map.insert(
        dbus_keys::SETUP_EVIDENCE_KEY.to_string(),
        ov(status.evidence.clone()),
    );
    map
}

fn setup_permission_to_dbus(status: &PermissionStatus) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    map.insert(
        dbus_keys::SETUP_KIND_KEY.to_string(),
        ov(status.kind.as_str().to_string()),
    );
    map.insert(
        dbus_keys::SETUP_STATE_KEY.to_string(),
        ov(status.state.as_str().to_string()),
    );
    map.insert(
        dbus_keys::SETUP_SUMMARY_KEY.to_string(),
        ov(status.summary.clone()),
    );
    map.insert(
        dbus_keys::SETUP_PATHS_KEY.to_string(),
        ov(status.paths.clone()),
    );
    map
}

fn setup_issue_to_dbus(issue: &SetupIssue) -> HashMap<String, OwnedValue> {
    let mut map = HashMap::new();
    map.insert(
        dbus_keys::SETUP_SEVERITY_KEY.to_string(),
        ov(issue.severity.as_str().to_string()),
    );
    map.insert(
        dbus_keys::SETUP_TITLE_KEY.to_string(),
        ov(issue.title.clone()),
    );
    map.insert(
        dbus_keys::SETUP_SUMMARY_KEY.to_string(),
        ov(issue.summary.clone()),
    );
    map.insert(
        dbus_keys::SETUP_GUIDANCE_KEY.to_string(),
        ov(issue.guidance.clone()),
    );
    map
}

fn cpu_path_access_to_dbus(path: &CpuPathAccess) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::CPU_PATH_PATH_KEY.to_string(),
        ov(path.path.clone()),
    );
    m.insert(
        dbus_keys::CPU_PATH_READABLE_KEY.to_string(),
        OwnedValue::from(path.readable),
    );
    m.insert(
        dbus_keys::CPU_PATH_WRITABLE_KEY.to_string(),
        OwnedValue::from(path.writable),
    );
    m
}

fn cpu_to_dbus(c: &CpuTelemetry) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert("timestamp_ms".to_string(), OwnedValue::from(c.timestamp_ms));
    if let Some(v) = c.temp_c {
        m.insert("temp_c".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = c.usage_percent {
        m.insert("usage_percent".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = c.avg_freq_mhz {
        m.insert("avg_freq_mhz".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = c.package_power_w {
        m.insert("package_power_w".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = &c.status {
        m.insert("status".to_string(), ov(v.clone()));
    }
    if let Some(v) = c.turbo_boost_enabled {
        m.insert("turbo_boost_enabled".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = &c.governor {
        m.insert("governor".to_string(), ov(v.clone()));
    }
    if let Some(v) = &c.epp {
        m.insert("epp".to_string(), ov(v.clone()));
    }
    if let Some(v) = c.min_freq_mhz {
        m.insert("min_freq_mhz".to_string(), OwnedValue::from(v as u64));
    }
    if let Some(v) = c.max_freq_mhz {
        m.insert("max_freq_mhz".to_string(), OwnedValue::from(v as u64));
    }
    if !c.per_core.is_empty() {
        let mut rows: Vec<HashMap<String, OwnedValue>> = Vec::with_capacity(c.per_core.len());
        for core in &c.per_core {
            let mut row = HashMap::new();
            row.insert(
                dbus_keys::CPU_LOGICAL_CPU_ID_KEY.to_string(),
                OwnedValue::from(core.logical_cpu_id as u64),
            );
            // Compatibility alias for older clients that still expect "core_id".
            row.insert(
                dbus_keys::CPU_CORE_ID_COMPAT_KEY.to_string(),
                OwnedValue::from(core.logical_cpu_id as u64),
            );
            if let Some(v) = core.physical_core_index {
                row.insert(
                    dbus_keys::CPU_PHYSICAL_CORE_INDEX_KEY.to_string(),
                    OwnedValue::from(v as u64),
                );
            }
            if let Some(v) = core.policy_id {
                row.insert(
                    dbus_keys::CPU_POLICY_ID_KEY.to_string(),
                    OwnedValue::from(v as u64),
                );
            }
            if let Some(v) = core.thread_index {
                row.insert(
                    dbus_keys::CPU_THREAD_INDEX_KEY.to_string(),
                    OwnedValue::from(v as u64),
                );
            }
            if let Some(v) = core.thread_count {
                row.insert(
                    dbus_keys::CPU_THREAD_COUNT_KEY.to_string(),
                    OwnedValue::from(v as u64),
                );
            }
            if let Some(v) = core.usage_percent {
                row.insert("usage_percent".to_string(), OwnedValue::from(v as f64));
            }
            if let Some(v) = core.current_freq_mhz {
                row.insert("current_freq_mhz".to_string(), OwnedValue::from(v as u64));
            }
            if let Some(v) = core.min_freq_mhz {
                row.insert("min_freq_mhz".to_string(), OwnedValue::from(v as u64));
            }
            if let Some(v) = core.max_freq_mhz {
                row.insert("max_freq_mhz".to_string(), OwnedValue::from(v as u64));
            }
            row.insert("online".to_string(), OwnedValue::from(core.online));
            rows.push(row);
        }
        m.insert(dbus_keys::CPU_TELEMETRY_PER_CORE_KEY.to_string(), ov(rows));
    }
    m
}

fn update_thermal_history_selected(
    history: &mut ThermalHistory,
    telemetry: &mut TelemetrySnapshot,
    timestamp_ms: u64,
    resume_gap: bool,
    selected_sensor_ids: &[String],
    fans: &[FanInfo],
) {
    let mut current = BTreeMap::from([
        ("cpu.package".to_string(), telemetry.cpu_temp_c),
        ("gpu.core".to_string(), telemetry.gpu_temp_c),
    ]);
    for sensor in &telemetry.thermal_sensors {
        if selected_sensor_ids.iter().any(|id| id == &sensor.id)
            && sensor.availability == "available"
            && sensor.unit == "°C"
        {
            current.insert(
                sensor.id.clone(),
                sensor.value.filter(|value| value.is_finite()),
            );
        }
    }
    let recognized_fans = recognized_fan_rpm(fans);
    let fan_series = ["cpu", "gpu", "mid"]
        .into_iter()
        .filter_map(|role| {
            let id = format!("fan.rpm.asus-wmi:{role}");
            if let Some(value) = recognized_fans.get(role) {
                Some((id, *value))
            } else {
                history.samples(&id).is_some().then_some((id, None))
            }
        })
        .collect::<Vec<_>>();
    let mut keep = ["cpu.package".to_string(), "gpu.core".to_string()]
        .into_iter()
        .chain(fan_series.iter().map(|(id, _)| id.clone()))
        .chain(selected_sensor_ids.iter().cloned())
        .collect::<std::collections::BTreeSet<_>>();
    keep.insert("cpu.package".into());
    keep.insert("gpu.core".into());
    let old_ids = history.sensor_ids().map(str::to_owned).collect::<Vec<_>>();
    for id in old_ids.iter().filter(|id| !keep.contains(*id)) {
        history.remove(id);
    }
    let existing = history.sensor_ids().map(str::to_owned).collect::<Vec<_>>();
    if resume_gap {
        let gap_timestamp = timestamp_ms.saturating_sub(1);
        for sensor_id in &existing {
            if sensor_id.starts_with("fan.rpm.asus-wmi:") {
                history.push_fan_rpm(sensor_id, gap_timestamp, None);
            } else {
                history.push(sensor_id, gap_timestamp, None);
            }
        }
    }
    for sensor_id in &existing {
        if sensor_id.starts_with("fan.rpm.asus-wmi:") {
            let value = fan_series
                .iter()
                .find(|(id, _)| id == sensor_id)
                .and_then(|(_, value)| *value);
            history.push_fan_rpm(sensor_id, timestamp_ms, value);
        } else if let Some(value) = current.get(sensor_id) {
            history.push(sensor_id, timestamp_ms, *value);
        } else if matches!(sensor_id.as_str(), "cpu.package" | "gpu.core") {
            history.push(sensor_id, timestamp_ms, None);
        } else {
            history.push_gap_if_needed(sensor_id, timestamp_ms);
        }
    }
    for (sensor_id, value) in current {
        if !existing.contains(&sensor_id) {
            history.push(&sensor_id, timestamp_ms, value);
        }
    }
    for (sensor_id, value) in &fan_series {
        if !existing.contains(sensor_id) {
            history.push_fan_rpm(sensor_id, timestamp_ms, *value);
        }
    }
    let mut series_ids = ["cpu.package", "gpu.core"]
        .into_iter()
        .filter(|id| history.samples(id).is_some())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for role in ["cpu", "gpu", "mid"] {
        let id = format!("fan.rpm.asus-wmi:{role}");
        if history.samples(&id).is_some() && series_ids.len() < THERMAL_HISTORY_WIRE_SENSORS {
            series_ids.push(id);
        }
    }
    for id in selected_sensor_ids {
        if history.samples(id).is_some()
            && !series_ids.contains(id)
            && series_ids.len() < THERMAL_HISTORY_WIRE_SENSORS
        {
            series_ids.push(id.clone());
        }
    }
    telemetry.thermal_history = series_ids
        .into_iter()
        .filter_map(|sensor_id| {
            let (mut snapshot, windows) = history.snapshot_windows(
                &sensor_id,
                timestamp_ms,
                THERMAL_HISTORY_WIRE_POINTS,
                THERMAL_HISTORY_RANGES_SECONDS,
            )?;
            snapshot.windows = windows;
            Some(snapshot)
        })
        .collect();
}

fn recognized_fan_rpm(fans: &[FanInfo]) -> HashMap<&'static str, Option<u32>> {
    let mut result = HashMap::new();
    for (id, role) in [
        ("asus-wmi:cpu", "cpu"),
        ("asus-wmi:gpu", "gpu"),
        ("asus-wmi:mid", "mid"),
    ] {
        let mut matches = fans.iter().filter(|fan| {
            fan.id == id && fan.mapping_confidence == FanMappingConfidence::HardwareLabel
        });
        let first = matches.next();
        if matches.next().is_none() {
            let Some(fan) = first else { continue };
            result.insert(
                role,
                if fan.freshness == "fresh" && fan.rpm_readable {
                    fan.current_rpm
                } else {
                    None
                },
            );
        }
    }
    result
}

fn record_thermal_history_at_boottime_selected(
    history: &mut ThermalHistory,
    telemetry: &mut TelemetrySnapshot,
    boottime_ms: Option<u64>,
    discontinuity: bool,
    selected_sensor_ids: &[String],
    fans: &[FanInfo],
) -> Option<u64> {
    let timestamp_ms = boottime_ms?;
    update_thermal_history_selected(
        history,
        telemetry,
        timestamp_ms,
        discontinuity,
        selected_sensor_ids,
        fans,
    );
    Some(timestamp_ms)
}

fn telemetry_to_dbus(t: &TelemetrySnapshot) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert("timestamp_ms".to_string(), OwnedValue::from(t.timestamp_ms));

    if let Some(v) = t.cpu_temp_c {
        m.insert("cpu_temp_c".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.gpu_temp_c {
        m.insert("gpu_temp_c".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.gpu_temp_collected_at_ms {
        m.insert(
            dbus_keys::telemetry::GPU_TEMP_COLLECTED_AT_MS.to_string(),
            OwnedValue::from(v),
        );
    }
    if let Some(v) = t.gpu_usage_percent {
        m.insert("gpu_usage_percent".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.gpu_vram_used_bytes {
        m.insert("gpu_vram_used_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.gpu_vram_total_bytes {
        m.insert("gpu_vram_total_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.gpu_core_clock_mhz {
        m.insert("gpu_core_clock_mhz".to_string(), OwnedValue::from(v as u64));
    }
    if let Some(v) = t.gpu_memory_clock_mhz {
        m.insert(
            "gpu_memory_clock_mhz".to_string(),
            OwnedValue::from(v as u64),
        );
    }
    if let Some(v) = t.gpu_power_w {
        m.insert("gpu_power_w".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.gpu_index {
        m.insert("gpu_index".to_string(), OwnedValue::from(v));
    }
    for (key, value) in [
        ("gpu_name", t.gpu_name.as_ref()),
        ("gpu_uuid", t.gpu_uuid.as_ref()),
        ("gpu_pci_bus_id", t.gpu_pci_bus_id.as_ref()),
        ("gpu_telemetry_provider", t.gpu_telemetry_provider.as_ref()),
        ("gpu_telemetry_status", t.gpu_telemetry_status.as_ref()),
    ] {
        if let Some(value) = value {
            m.insert(key.to_string(), ov(value.clone()));
        }
    }
    if !t.temps_c.is_empty() {
        let temps: HashMap<String, f64> = t
            .temps_c
            .iter()
            .map(|(k, v)| (k.clone(), *v as f64))
            .collect();
        m.insert("temps_c".to_string(), OwnedValue::from(temps));
    }
    if !t.fans_rpm.is_empty() {
        let fans: HashMap<String, u32> = t.fans_rpm.iter().map(|(k, v)| (k.clone(), *v)).collect();
        m.insert("fans_rpm".to_string(), OwnedValue::from(fans));
    }
    if !t.fan_rows.is_empty() {
        m.insert(
            dbus_keys::TELEMETRY_FAN_ROWS_KEY.to_string(),
            ov(t.fan_rows.iter().map(fan_row_to_dbus).collect::<Vec<_>>()),
        );
    }
    if !t.thermal_sensors.is_empty() {
        m.insert(
            dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY.to_string(),
            ov(t.thermal_sensors
                .iter()
                .take(128)
                .map(thermal_sensor_to_dbus)
                .collect::<Vec<_>>()),
        );
    }
    if !t.thermal_history.is_empty() {
        m.insert(
            dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY.to_string(),
            ov(t.thermal_history
                .iter()
                .take(THERMAL_HISTORY_WIRE_SENSORS)
                .map(thermal_history_to_dbus)
                .collect::<Vec<_>>()),
        );
    }
    if !t.thermal_diagnostics.is_empty() {
        m.insert(
            dbus_keys::TELEMETRY_THERMAL_DIAGNOSTICS_KEY.into(),
            ov(t.thermal_diagnostics
                .iter()
                .skip(t.thermal_diagnostics.len().saturating_sub(64))
                .map(thermal_diagnostic_to_dbus)
                .collect::<Vec<_>>()),
        );
    }
    if let Some(ps) = t.power_source {
        m.insert("power_source".to_string(), ov(power_source_to_str(ps)));
    }
    if let Some(v) = t.battery_percent {
        m.insert("battery_percent".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.ac_online {
        m.insert("ac_online".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.battery_state {
        m.insert("battery_state".to_string(), ov(battery_state_to_str(v)));
    }
    if let Some(v) = t.battery_health_percent {
        m.insert(
            "battery_health_percent".to_string(),
            OwnedValue::from(v as f64),
        );
    }
    if let Some(capacity) = t.battery_capacity.and_then(|capacity| {
        rog_core::BatteryCapacity::new(capacity.design, capacity.full_charge, capacity.unit)
    }) {
        m.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN.to_string(),
            OwnedValue::from(capacity.design as f64),
        );
        m.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL.to_string(),
            OwnedValue::from(capacity.full_charge as f64),
        );
        m.insert(
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT.to_string(),
            ov(capacity.unit.label()),
        );
    }
    if let Some(v) = t.battery_cycle_count {
        m.insert("battery_cycle_count".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.battery_charge_power_w {
        m.insert(
            "battery_charge_power_w".to_string(),
            OwnedValue::from(v as f64),
        );
    }
    if let Some(v) = t.battery_discharge_power_w {
        m.insert(
            "battery_discharge_power_w".to_string(),
            OwnedValue::from(v as f64),
        );
    }
    if let Some(v) = t.battery_time_to_empty_s {
        m.insert("battery_time_to_empty_s".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.battery_time_to_full_s {
        m.insert("battery_time_to_full_s".to_string(), OwnedValue::from(v));
    }

    // Memory.
    if let Some(v) = t.mem_total_bytes {
        m.insert("mem_total_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_used_bytes {
        m.insert("mem_used_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_used_percent {
        m.insert("mem_used_percent".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.mem_available_bytes {
        m.insert("mem_available_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_free_bytes {
        m.insert("mem_free_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_cached_bytes {
        m.insert("mem_cached_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_buffers_bytes {
        m.insert("mem_buffers_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_shared_bytes {
        m.insert("mem_shared_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_anon_bytes {
        m.insert("mem_anon_bytes".to_string(), OwnedValue::from(v));
    }

    if let Some(v) = t.swap_total_bytes {
        m.insert("swap_total_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.swap_used_bytes {
        m.insert("swap_used_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.swap_free_bytes {
        m.insert("swap_free_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.swap_in_pages_per_s {
        m.insert(
            "swap_in_pages_per_s".to_string(),
            OwnedValue::from(v as f64),
        );
    }
    if let Some(v) = t.swap_out_pages_per_s {
        m.insert(
            "swap_out_pages_per_s".to_string(),
            OwnedValue::from(v as f64),
        );
    }
    if let Some(v) = t.zram_total_bytes {
        m.insert("zram_total_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.zram_used_bytes {
        m.insert("zram_used_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.zswap_enabled {
        m.insert("zswap_enabled".to_string(), OwnedValue::from(v));
    }

    if let Some(v) = t.psi_mem_some_avg10 {
        m.insert("psi_mem_some_avg10".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.psi_mem_some_avg60 {
        m.insert("psi_mem_some_avg60".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.psi_mem_some_avg300 {
        m.insert(
            "psi_mem_some_avg300".to_string(),
            OwnedValue::from(v as f64),
        );
    }
    if let Some(v) = t.psi_mem_full_avg10 {
        m.insert("psi_mem_full_avg10".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.psi_mem_full_avg60 {
        m.insert("psi_mem_full_avg60".to_string(), OwnedValue::from(v as f64));
    }
    if let Some(v) = t.psi_mem_full_avg300 {
        m.insert(
            "psi_mem_full_avg300".to_string(),
            OwnedValue::from(v as f64),
        );
    }

    if let Some(v) = t.mem_active_bytes {
        m.insert("mem_active_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_inactive_bytes {
        m.insert("mem_inactive_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_dirty_bytes {
        m.insert("mem_dirty_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_writeback_bytes {
        m.insert("mem_writeback_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_slab_bytes {
        m.insert("mem_slab_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_sreclaimable_bytes {
        m.insert("mem_sreclaimable_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_sunreclaim_bytes {
        m.insert("mem_sunreclaim_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_pagetables_bytes {
        m.insert("mem_pagetables_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_kernelstack_bytes {
        m.insert("mem_kernelstack_bytes".to_string(), OwnedValue::from(v));
    }
    if let Some(v) = t.mem_mapped_bytes {
        m.insert("mem_mapped_bytes".to_string(), OwnedValue::from(v));
    }

    if let Some(ref v) = t.mem_top_processes {
        m.insert("mem_top_processes".to_string(), ov(v.clone()));
    }
    if let Some(ref rows) = t.mem_top_processes_rows {
        let mut out_rows: Vec<HashMap<String, OwnedValue>> = Vec::with_capacity(rows.len());
        for p in rows {
            let mut r = HashMap::new();
            r.insert("user".to_string(), ov(p.user.clone()));
            r.insert("pid".to_string(), OwnedValue::from(p.pid));
            r.insert("rss_bytes".to_string(), OwnedValue::from(p.rss_bytes));
            r.insert("swap_bytes".to_string(), OwnedValue::from(p.swap_bytes));
            r.insert("name".to_string(), ov(p.name.clone()));
            out_rows.push(r);
        }
        m.insert("mem_top_processes_rows".to_string(), ov(out_rows));
    }
    m
}

fn thermal_history_to_dbus(
    history: &rog_core::ThermalHistorySnapshot,
) -> HashMap<String, OwnedValue> {
    let mut row = HashMap::new();
    row.insert(
        "sensor_id".into(),
        ov(history.sensor_id.chars().take(128).collect::<String>()),
    );
    row.insert(
        "metric".into(),
        ov(match history.metric {
            ThermalHistoryMetric::TemperatureCelsius => "temperature_celsius",
            ThermalHistoryMetric::FanRpm => "fan_rpm",
        }),
    );
    for (key, value) in [
        ("minimum", history.stats.minimum),
        ("maximum", history.stats.maximum),
        ("average", history.stats.average),
    ] {
        if let Some(value) = value.filter(|value| value.is_finite()) {
            row.insert(key.into(), OwnedValue::from(value as f64));
        }
    }
    row.insert(
        "sample_count".into(),
        OwnedValue::from(history.stats.sample_count as u64),
    );
    row.insert(
        "unavailable_count".into(),
        OwnedValue::from(history.stats.unavailable_count as u64),
    );
    row.insert(
        "windows".into(),
        ov(history
            .windows
            .iter()
            .take(THERMAL_HISTORY_RANGES_SECONDS.len())
            .map(|window| {
                let mut window_row = HashMap::<String, OwnedValue>::new();
                window_row.insert(
                    "range_seconds".into(),
                    OwnedValue::from(window.range_seconds),
                );
                for (key, value) in [
                    ("minimum", window.stats.minimum),
                    ("maximum", window.stats.maximum),
                    ("average", window.stats.average),
                ] {
                    if let Some(value) = value.filter(|value| value.is_finite()) {
                        window_row.insert(key.into(), OwnedValue::from(value as f64));
                    }
                }
                window_row.insert(
                    "sample_count".into(),
                    OwnedValue::from(window.stats.sample_count as u64),
                );
                window_row.insert(
                    "unavailable_count".into(),
                    OwnedValue::from(window.stats.unavailable_count as u64),
                );
                window_row.insert(
                    "points".into(),
                    ov(window
                        .points
                        .iter()
                        .take(THERMAL_HISTORY_WIRE_POINTS)
                        .map(history_point_to_dbus)
                        .collect::<Vec<_>>()),
                );
                window_row
            })
            .collect::<Vec<_>>()),
    );
    row
}

fn history_point_to_dbus(point: &rog_core::HistoryPoint) -> HashMap<String, OwnedValue> {
    let mut row = HashMap::<String, OwnedValue>::new();
    row.insert("timestamp_ms".into(), OwnedValue::from(point.timestamp_ms));
    if point.break_before {
        row.insert("break_before".into(), OwnedValue::from(true));
    }
    if let Some(value) = point.value.filter(|value| value.is_finite()) {
        row.insert("value".into(), OwnedValue::from(value as f64));
    }
    row
}

fn thermal_diagnostic_to_dbus(
    event: &rog_core::ThermalDiagnosticEvent,
) -> HashMap<String, OwnedValue> {
    let mut row = HashMap::new();
    row.insert("timestamp_ms".into(), OwnedValue::from(event.timestamp_ms));
    for (key, value) in [
        ("source", &event.source),
        ("severity", &event.severity),
        ("evidence", &event.evidence),
        ("explanation", &event.explanation),
        ("limitations", &event.limitations),
    ] {
        row.insert(key.into(), ov(value.chars().take(256).collect::<String>()));
    }
    row
}

fn thermal_sensor_to_dbus(sensor: &rog_core::ThermalSensor) -> HashMap<String, OwnedValue> {
    let mut row = HashMap::new();
    for (key, value) in [
        ("id", &sensor.id),
        ("original_label", &sensor.original_label),
        ("name", &sensor.name),
        ("component", &sensor.component),
        ("unit", &sensor.unit),
        ("provider", &sensor.provider),
        ("availability", &sensor.availability),
        ("identity_confidence", &sensor.identity_confidence),
    ] {
        row.insert(
            key.to_string(),
            ov(value.chars().take(256).collect::<String>()),
        );
    }
    row.insert(
        "collected_at_ms".into(),
        OwnedValue::from(sensor.collected_at_ms),
    );
    if let Some(value) = sensor.value.filter(|value| value.is_finite()) {
        row.insert("value".into(), OwnedValue::from(value as f64));
    }
    if let Some(value) = sensor.last_successful_at_ms {
        row.insert("last_successful_at_ms".into(), OwnedValue::from(value));
    }
    if let Some(value) = sensor.hardware_sample_age_ms {
        row.insert("hardware_sample_age_ms".into(), OwnedValue::from(value));
    }
    if let Some(value) = &sensor.diagnostic_reason {
        row.insert(
            "diagnostic_reason".into(),
            ov(value.chars().take(256).collect::<String>()),
        );
    }
    row
}

fn fan_row_to_dbus(fan: &FanTelemetry) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::FAN_ROW_STABLE_ID_KEY.to_string(),
        ov(fan.stable_id.clone()),
    );
    m.insert(
        dbus_keys::FAN_ROW_HWMON_DEVICE_KEY.to_string(),
        ov(fan.hwmon_device.clone()),
    );
    m.insert(
        dbus_keys::FAN_ROW_HWMON_PATH_KEY.to_string(),
        ov(fan.hwmon_path.clone()),
    );
    m.insert(
        dbus_keys::FAN_ROW_INPUT_PATH_KEY.to_string(),
        ov(fan.input_path.clone()),
    );
    if let Some(raw_label) = &fan.raw_label {
        m.insert(
            dbus_keys::FAN_ROW_RAW_LABEL_KEY.to_string(),
            ov(raw_label.clone()),
        );
    }
    m.insert(
        dbus_keys::FAN_ROW_DISPLAY_LABEL_KEY.to_string(),
        ov(fan.display_label.clone()),
    );
    if let Some(rpm) = fan.rpm {
        m.insert(
            dbus_keys::FAN_ROW_RPM_KEY.to_string(),
            OwnedValue::from(rpm),
        );
    }
    m.insert(
        dbus_keys::FAN_ROW_SOURCE_KEY.to_string(),
        ov(fan.source.clone()),
    );
    m.insert(
        dbus_keys::FAN_ROW_SAMPLED_AT_MS_KEY.to_string(),
        OwnedValue::from(fan.sampled_at_ms),
    );
    m.insert(
        dbus_keys::FAN_ROW_FRESHNESS_KEY.to_string(),
        ov(fan.freshness.clone()),
    );
    m.insert(
        dbus_keys::FAN_ROW_TELEMETRY_AVAILABLE_KEY.to_string(),
        OwnedValue::from(fan.telemetry_available),
    );
    m.insert(
        dbus_keys::FAN_ROW_TELEMETRY_REASON_KEY.to_string(),
        ov(fan.telemetry_reason.clone()),
    );
    m
}

fn power_source_to_str(p: PowerSource) -> &'static str {
    match p {
        PowerSource::Ac => "Ac",
        PowerSource::Battery => "Battery",
    }
}

fn battery_state_to_str(s: BatteryState) -> &'static str {
    match s {
        BatteryState::Unknown => "Unknown",
        BatteryState::Charging => "Charging",
        BatteryState::Discharging => "Discharging",
        BatteryState::Empty => "Empty",
        BatteryState::Full => "Full",
        BatteryState::PendingCharge => "PendingCharge",
        BatteryState::PendingDischarge => "PendingDischarge",
        BatteryState::NotCharging => "NotCharging",
    }
}

fn profile_to_str(profile: PerformanceProfile) -> &'static str {
    match profile {
        PerformanceProfile::Silent => "Silent",
        PerformanceProfile::Balanced => "Balanced",
        PerformanceProfile::Turbo => "Turbo",
        PerformanceProfile::Custom(_) => "Custom",
    }
}

fn confirm_profile_readback(
    current: &mut Option<PerformanceProfile>,
    requested: &PerformanceProfile,
    readback: rog_core::RogResult<PerformanceProfile>,
) -> rog_core::RogResult<()> {
    // A failed readback invalidates the cached confirmation; a mismatch retains the actual value.
    *current = readback.as_ref().ok().cloned();
    let actual = readback?;
    if &actual != requested {
        return Err(rog_core::RogError::TransientFailure(
            "performance profile readback did not confirm the requested value".into(),
        ));
    }
    Ok(())
}

fn apply_supergfx_probe_to_caps(caps: &mut DeviceCaps, probe: &SupergfxCaps) {
    caps.gpu_backend = "supergfxd".to_string();
    caps.gpu_supported_modes = probe.raw_supported_modes.clone();
    caps.has_gpu_modes = !caps.gpu_supported_modes.is_empty();
    caps.gpu_external_authorization = "external_service".to_string();
    caps.requires_reboot_for_gpu_switch = probe.requires_reboot_hint;
    apply_gpu_switch_status_to_caps(
        caps,
        &SupergfxSwitchStatus {
            state: probe.switch_state,
            hint: probe.switch_hint.clone(),
        },
    );
}

fn apply_supergfx_unavailable_to_caps(caps: &mut DeviceCaps, connect_failed: bool) {
    caps.gpu_backend = "none".to_string();
    caps.gpu_external_authorization = "unavailable".to_string();
    caps.gpu_switch_state = GpuSwitchState::Unavailable;
    if connect_failed {
        caps.gpu_switch_hint =
            "supergfxd was detected indirectly but its system API was unreachable.".to_string();
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            "GPU mode switching needs supergfxd, but the system backend could not be reached right now.",
        );
    } else {
        caps.gpu_switch_hint =
            "supergfxd is not available; root access is not a substitute.".to_string();
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::MissingBackend,
            "Install and start supergfxd to enable GPU mode switching; running ROG Helper as root would not provide this backend.",
        );
    }
}

fn apply_gpu_switch_status_to_caps(caps: &mut DeviceCaps, status: &SupergfxSwitchStatus) {
    caps.gpu_switch_state = status.state;
    caps.gpu_switch_hint = status.hint.clone();
    caps.requires_logout_for_gpu_switch = status.state == GpuSwitchState::LogoutRequired;
    caps.requires_reboot_for_gpu_switch |= status.state == GpuSwitchState::RebootRequired;

    if !caps.has_gpu_modes {
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::Unsupported,
            "supergfxd is available, but this machine does not expose switchable GPU modes.",
        );
    } else if status.state.blocks_new_switch() {
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            format!(
                "supergfxd is waiting for a GPU transition to complete: {}",
                status.hint
            ),
        );
    } else if status.state == GpuSwitchState::Unavailable {
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            "supergfxd is present, but GPU switching is currently unavailable.",
        );
    } else {
        caps.gpu_external_authorization = "external_service".to_string();
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::Available,
            "GPU mode switching is available through supergfxd; any authorization is owned by that external service.",
        );
    }
}

fn gpu_mode_to_str(mode: GpuMode) -> String {
    match mode {
        GpuMode::Integrated => "Integrated".to_string(),
        GpuMode::Hybrid => "Hybrid".to_string(),
        GpuMode::Dedicated => "Dedicated".to_string(),
        GpuMode::Other(name) => name,
    }
}

fn parse_profile_request(v: &str) -> Result<PerformanceProfile, String> {
    let key: String = v
        .to_ascii_lowercase()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();

    match key.as_str() {
        "silent" | "quiet" | "lowpower" => Ok(PerformanceProfile::Silent),
        "balanced" => Ok(PerformanceProfile::Balanced),
        "turbo" | "performance" => Ok(PerformanceProfile::Turbo),
        "custom" => Ok(PerformanceProfile::Custom("Custom".to_string())),
        _ => Err(format!(
            "unknown profile '{v}', expected Silent|Balanced|Turbo"
        )),
    }
}

fn parse_gpu_mode_request(v: &str) -> Result<GpuMode, String> {
    let key: String = v
        .to_ascii_lowercase()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();

    match key.as_str() {
        "integrated" => Ok(GpuMode::Integrated),
        "hybrid" | "dynamic" | "optimus" => Ok(GpuMode::Hybrid),
        "dedicated" | "discrete" => Ok(GpuMode::Dedicated),
        "asusmuxdgpu" => Ok(GpuMode::Other("AsusMuxDgpu".to_string())),
        "nvidianomodeset" => Ok(GpuMode::Other("NvidiaNoModeset".to_string())),
        "asusegpu" => Ok(GpuMode::Other("AsusEgpu".to_string())),
        "vfio" => Ok(GpuMode::Other("Vfio".to_string())),
        "none" => Ok(GpuMode::Other("None".to_string())),
        _ => Err(format!(
            "unknown GPU mode '{v}'; choose one of the modes reported by supergfxd"
        )),
    }
}

fn cpu_access_warning(caps: &CpuCaps) -> Option<String> {
    let blocked = caps
        .control_access
        .iter()
        .filter(|control| {
            matches!(
                control.status,
                CpuAccessState::PermissionDenied
                    | CpuAccessState::AuthorizationRequired
                    | CpuAccessState::AuthorizationDenied
                    | CpuAccessState::HelperMissing
                    | CpuAccessState::ReadOnly
                    | CpuAccessState::MissingBackend
                    | CpuAccessState::TemporarilyUnavailable
            )
        })
        .collect::<Vec<_>>();

    if blocked.is_empty() {
        return None;
    }

    if blocked
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationRequired)
    {
        return Some(
            "Administrator access is required for some supported CPU controls; authorization occurs only when Apply is used."
                .to_string(),
        );
    }

    if blocked
        .iter()
        .any(|control| control.status == CpuAccessState::AuthorizationDenied)
    {
        return Some(
            "Administrator authorization was denied for a CPU control. Apply again to retry."
                .to_string(),
        );
    }

    if blocked
        .iter()
        .any(|control| control.status == CpuAccessState::HelperMissing)
    {
        return Some(
            "Some supported CPU controls need rog-helper-privileged, but the helper is unavailable."
                .to_string(),
        );
    }

    if blocked
        .iter()
        .all(|control| control.status == CpuAccessState::PermissionDenied)
    {
        return Some(
            "CPU write access is blocked: detected CPU sysfs control paths are readable but not writable by the current user."
                .to_string(),
        );
    }

    if blocked
        .iter()
        .any(|control| control.status == CpuAccessState::MissingBackend)
    {
        return Some(
            "Some CPU controls are unavailable because the required sysfs backend was not detected."
                .to_string(),
        );
    }

    if blocked
        .iter()
        .any(|control| control.status == CpuAccessState::TemporarilyUnavailable)
    {
        return Some(
            "Some CPU controls are temporarily unavailable; inspect CPU diagnostics for the affected sysfs paths."
                .to_string(),
        );
    }

    None
}

fn apply_cpu_privilege_to_caps(caps: &mut CpuCaps, privilege: &CpuPrivilegeState) {
    let helper_ready = privilege.status.privileged_helper_reachable
        && privilege.status.privileged_helper_compatible
        && privilege.status.polkit_available
        && privilege
            .status
            .privileged_categories_available
            .contains(&rog_core::PrivilegedCategory::Cpu);
    for control in &mut caps.control_access {
        control.direct_write = control.status == CpuAccessState::Available;
        if control.direct_write {
            control.privileged_write = false;
            control.authorization = CpuAuthorization::NotRequired;
            continue;
        }
        if !matches!(
            control.status,
            CpuAccessState::PermissionDenied
                | CpuAccessState::AuthorizationRequired
                | CpuAccessState::AuthorizationDenied
                | CpuAccessState::HelperMissing
                | CpuAccessState::ReadOnly
        ) {
            continue;
        }
        if helper_ready {
            control.privileged_write = true;
            control.authorization = privilege.authorization;
            control.status = if privilege.authorization == CpuAuthorization::Denied {
                CpuAccessState::AuthorizationDenied
            } else {
                CpuAccessState::AuthorizationRequired
            };
            control.reason = if privilege.authorization == CpuAuthorization::Denied {
                "Administrator authorization was denied. Apply to retry.".to_string()
            } else {
                "Administrator access is required. Apply to authenticate.".to_string()
            };
        } else if !privilege.status.privileged_helper_installed
            || !privilege.status.privileged_helper_reachable
        {
            control.status = CpuAccessState::HelperMissing;
            control.authorization = CpuAuthorization::Unavailable;
            control.reason =
                "The privileged CPU helper is not installed or cannot be reached.".to_string();
        } else {
            control.status = CpuAccessState::ReadOnly;
            control.authorization = CpuAuthorization::Unavailable;
            control.reason = "The CPU control is supported, but no compatible authorized write route is available."
                .to_string();
        }
    }
    caps.policy_writable = caps
        .control_access
        .iter()
        .any(|control| control.status.is_actionable());
}

fn cpu_diagnostics_text(caps: &CpuCaps, cpu: &CpuTelemetry) -> String {
    let mut out = String::new();
    out.push_str("CPU Diagnostics\n");
    out.push_str("================\n");
    out.push_str(&format!("has_cpufreq: {}\n", caps.has_cpufreq));
    out.push_str(&format!("has_governor: {}\n", caps.has_governor));
    out.push_str(&format!("has_epp: {}\n", caps.has_epp));
    out.push_str(&format!("has_boost_toggle: {}\n", caps.has_boost_toggle));
    out.push_str(&format!("has_package_power: {}\n", caps.has_package_power));
    out.push_str(&format!("policy_writable: {}\n", caps.policy_writable));
    out.push_str(&format!("cpu_count (physical cores): {}\n", caps.cpu_count));
    out.push_str(&format!(
        "thread_count (logical threads): {}\n",
        caps.thread_count
    ));
    if let Some(driver) = &caps.scaling_driver {
        out.push_str(&format!("scaling_driver: {driver}\n"));
    }
    if !caps.governor_choices.is_empty() {
        out.push_str(&format!(
            "governor_choices: {}\n",
            caps.governor_choices.join(", ")
        ));
    }
    if !caps.epp_choices.is_empty() {
        out.push_str(&format!("epp_choices: {}\n", caps.epp_choices.join(", ")));
    }
    if !caps.control_access.is_empty() {
        out.push_str("\nWrite Access\n");
        out.push_str("------------\n");
        for control in &caps.control_access {
            let supported = !matches!(
                control.status,
                CpuAccessState::Unknown
                    | CpuAccessState::Unsupported
                    | CpuAccessState::MissingBackend
            );
            out.push_str(&format!("{}:\n", control.kind.as_str()));
            out.push_str(&format!("  supported: {supported}\n"));
            out.push_str(&format!("  direct_write: {}\n", control.direct_write));
            out.push_str(&format!(
                "  privileged_write: {}\n",
                control.privileged_write
            ));
            out.push_str(&format!(
                "  authorization: {}\n",
                control.authorization.as_str()
            ));
            out.push_str(&format!("  status: {}", control.status.as_str()));
            if !control.reason.is_empty() {
                out.push_str(&format!(" ({})", control.reason));
            }
            out.push('\n');
            for path in &control.paths {
                out.push_str(&format!(
                    "  [{}{}] {}\n",
                    if path.readable { "r" } else { "-" },
                    if path.writable { "w" } else { "-" },
                    path.path
                ));
            }
        }
        out.push_str("\nSuggested checks\n");
        out.push_str("----------------\n");
        out.push_str("  ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_governor\n");
        out.push_str(
            "  ls -l /sys/devices/system/cpu/cpufreq/policy*/energy_performance_preference\n",
        );
        out.push_str("  ls -l /sys/devices/system/cpu/cpufreq/policy*/scaling_{min,max}_freq\n");
        out.push_str("  ls -l /sys/devices/system/cpu/intel_pstate/no_turbo\n");
        out.push_str("  ls -l /sys/devices/system/cpu/cpu*/online\n");
        out.push_str("  systemctl --user restart rog-helperd\n");
    }

    out.push_str("\nCurrent\n");
    out.push_str("-------\n");
    out.push_str(&format!("temp_c: {:?}\n", cpu.temp_c));
    out.push_str(&format!("usage_percent: {:?}\n", cpu.usage_percent));
    out.push_str(&format!("avg_freq_mhz: {:?}\n", cpu.avg_freq_mhz));
    out.push_str(&format!("package_power_w: {:?}\n", cpu.package_power_w));
    out.push_str(&format!("status: {:?}\n", cpu.status));
    out.push_str(&format!(
        "turbo_boost_enabled: {:?}\n",
        cpu.turbo_boost_enabled
    ));
    out.push_str(&format!("governor: {:?}\n", cpu.governor));
    out.push_str(&format!("epp: {:?}\n", cpu.epp));
    out.push_str(&format!("min_freq_mhz: {:?}\n", cpu.min_freq_mhz));
    out.push_str(&format!("max_freq_mhz: {:?}\n", cpu.max_freq_mhz));

    out.push_str("\nLogical CPUs / Threads\n");
    out.push_str("----------------------\n");
    out.push_str("cpu  pcore  thr   pol   online  usage%  cur_mhz  min_mhz  max_mhz\n");
    for core in &cpu.per_core {
        let thread_label = match (core.thread_index, core.thread_count) {
            (Some(index), Some(count)) => format!("{index}/{count}"),
            _ => "-".to_string(),
        };
        out.push_str(&format!(
            "{:<3}  {:<5}  {:<4}  {:<4}  {:<6}  {:<6}  {:<7}  {:<7}  {:<7}\n",
            core.logical_cpu_id,
            core.physical_core_index
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            thread_label,
            core.policy_id
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            if core.online { "yes" } else { "no" },
            core.usage_percent
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "-".to_string()),
            core.current_freq_mhz
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            core.min_freq_mhz
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            core.max_freq_mhz
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
        ));
    }

    if !caps.sysfs_paths.is_empty() {
        out.push_str("\nDetected sysfs paths\n");
        out.push_str("-------------------\n");
        for p in &caps.sysfs_paths {
            out.push_str(&format!("{p}\n"));
        }
    }

    out
}

fn format_top_processes_text(rows: &[rog_core::TopProcessMem]) -> String {
    let mut out = String::new();
    out.push_str("USER        PID      RSS     SWAP  NAME\n");
    out.push_str("----------------------------------------\n");
    for p in rows {
        out.push_str(&format!(
            "{user:<10} {pid:>6} {rss:>8} {swap:>8}  {name}\n",
            user = p.user,
            pid = p.pid,
            rss = format_bytes_short(p.rss_bytes),
            swap = format_bytes_short(p.swap_bytes),
            name = p.name
        ));
    }
    out
}

fn format_bytes_short(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= 10.0 * GIB {
        format!("{:.0}G", b / GIB)
    } else if b >= GIB {
        format!("{:.1}G", b / GIB)
    } else if b >= 10.0 * MIB {
        format!("{:.0}M", b / MIB)
    } else if b >= MIB {
        format!("{:.1}M", b / MIB)
    } else if b >= 10.0 * KIB {
        format!("{:.0}K", b / KIB)
    } else if b >= KIB {
        format!("{:.1}K", b / KIB)
    } else {
        format!("{bytes}B")
    }
}

fn ov<T>(v: T) -> OwnedValue
where
    T: Into<Value<'static>>,
{
    OwnedValue::try_from(v.into()).expect("OwnedValue conversion should succeed")
}

fn u64_from_map(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u64> {
    let v = map.get(key)?;
    u64::try_from(v)
        .ok()
        .or_else(|| u32::try_from(v).ok().map(|v| v as u64))
}

fn optional_lighting_string(
    map: &HashMap<String, OwnedValue>,
    key: &str,
) -> fdo::Result<Option<String>> {
    map.get(key)
        .map(|value| {
            let value = <&str>::try_from(value)
                .map_err(|_| fdo::Error::InvalidArgs(format!("lighting {key} must be a string")))?;
            let value = value.trim();
            if value.is_empty() {
                return Err(fdo::Error::InvalidArgs(format!(
                    "lighting {key} cannot be empty"
                )));
            }
            Ok(value.to_string())
        })
        .transpose()
}

fn asusd_speed(speed: &LightingSpeed) -> fdo::Result<AsusdAuraSpeed> {
    match speed {
        LightingSpeed::Slow => Ok(AsusdAuraSpeed::Low),
        LightingSpeed::Medium => Ok(AsusdAuraSpeed::Med),
        LightingSpeed::Fast => Ok(AsusdAuraSpeed::High),
        LightingSpeed::Other(value) => Err(fdo::Error::NotSupported(format!(
            "Aura speed '{value}' is not part of the verified asusd contract"
        ))),
    }
}

fn asusd_direction(direction: &LightingDirection) -> fdo::Result<AsusdAuraDirection> {
    match direction {
        LightingDirection::Right => Ok(AsusdAuraDirection::Right),
        LightingDirection::Left => Ok(AsusdAuraDirection::Left),
        LightingDirection::Up => Ok(AsusdAuraDirection::Up),
        LightingDirection::Down => Ok(AsusdAuraDirection::Down),
        other => Err(fdo::Error::NotSupported(format!(
            "Aura direction '{}' is not part of the verified asusd contract",
            other.label()
        ))),
    }
}

fn asusd_zone(zone: &str) -> fdo::Result<AsusdAuraZone> {
    let key = zone
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    match key.as_str() {
        "all" | "allzones" => Ok(AsusdAuraZone::All),
        "keyboardzone1" => Ok(AsusdAuraZone::KeyboardZone1),
        "keyboardzone2" => Ok(AsusdAuraZone::KeyboardZone2),
        "keyboardzone3" => Ok(AsusdAuraZone::KeyboardZone3),
        "keyboardzone4" => Ok(AsusdAuraZone::KeyboardZone4),
        "logo" | "roglogo" => Ok(AsusdAuraZone::Logo),
        "lightbarleft" => Ok(AsusdAuraZone::LightbarLeft),
        "lightbarright" => Ok(AsusdAuraZone::LightbarRight),
        _ => Err(fdo::Error::NotSupported(format!(
            "Aura zone '{zone}' is not part of the verified asusd contract"
        ))),
    }
}

fn fan_curve_from_dbus(
    fan_id: &str,
    map: &HashMap<String, OwnedValue>,
) -> rog_core::RogResult<FanCurve> {
    let rows = map
        .get(dbus_keys::fan_curves::POINTS)
        .cloned()
        .and_then(|value| Vec::<HashMap<String, OwnedValue>>::try_from(value).ok())
        .ok_or_else(|| {
            rog_core::RogError::InvalidInput("fan curve requires a points array".to_string())
        })?;
    let mut points = Vec::with_capacity(rows.len());
    for row in rows {
        let temp_c = u64_from_map(&row, dbus_keys::fan_curves::TEMP_C)
            .and_then(|value| u8::try_from(value).ok())
            .ok_or_else(|| {
                rog_core::RogError::InvalidInput("fan curve point missing temp_c".to_string())
            })?;
        let duty_percent = u64_from_map(&row, dbus_keys::fan_curves::SPEED_PERCENT)
            .or_else(|| u64_from_map(&row, dbus_keys::fan_curves::DUTY_PERCENT_COMPAT))
            .and_then(|value| u8::try_from(value).ok())
            .ok_or_else(|| {
                rog_core::RogError::InvalidInput(
                    "fan curve point missing speed_percent".to_string(),
                )
            })?;
        points.push(FanPoint {
            temp_c,
            duty_percent,
        });
    }
    let curve = FanCurve {
        domain: FanDomain::Other(fan_id.to_string()),
        points,
    };
    curve.validate_safe(rog_core::FanCurvePolicy::default())?;
    Ok(curve)
}

fn map_rog_error_to_fdo(e: rog_core::RogError) -> fdo::Error {
    match e {
        rog_core::RogError::DependencyMissing(msg) => fdo::Error::Failed(msg),
        rog_core::RogError::NotSupported(msg) => fdo::Error::NotSupported(msg),
        rog_core::RogError::PermissionDenied(msg) => fdo::Error::AccessDenied(msg),
        rog_core::RogError::InvalidInput(msg) => fdo::Error::InvalidArgs(msg),
        rog_core::RogError::TransientFailure(msg) => fdo::Error::TimedOut(msg),
        rog_core::RogError::TemporarilyUnavailable(msg) => fdo::Error::Failed(msg),
        rog_core::RogError::Unexpected(msg) => fdo::Error::Failed(msg),
    }
}

fn privileged_status_to_dbus(status: &rog_core::PrivilegedStatus) -> HashMap<String, OwnedValue> {
    use dbus_keys::privileged_status as keys;

    let mut map = HashMap::new();
    map.insert(
        keys::SYSTEM_BUS_CONNECTED.to_string(),
        OwnedValue::from(status.system_bus_connected),
    );
    map.insert(
        keys::HELPER_INSTALLED.to_string(),
        OwnedValue::from(status.privileged_helper_installed),
    );
    map.insert(
        keys::HELPER_REACHABLE.to_string(),
        OwnedValue::from(status.privileged_helper_reachable),
    );
    map.insert(
        keys::HELPER_COMPATIBLE.to_string(),
        OwnedValue::from(status.privileged_helper_compatible),
    );
    map.insert(
        keys::HELPER_VERSION.to_string(),
        ov(status.privileged_helper_version.clone().unwrap_or_default()),
    );
    map.insert(
        keys::POLKIT_AVAILABLE.to_string(),
        OwnedValue::from(status.polkit_available),
    );
    map.insert(
        keys::AUTHORIZATION_BACKEND.to_string(),
        ov(status.authorization_backend.clone()),
    );
    map.insert(
        keys::AUTHORIZATION_STATE.to_string(),
        ov(status.authorization_state.as_str().to_string()),
    );
    map.insert(
        keys::CATEGORIES_AVAILABLE.to_string(),
        ov(status
            .privileged_categories_available
            .iter()
            .map(|category| category.as_str().to_string())
            .collect::<Vec<_>>()),
    );
    map
}

impl RogHelperDaemon {
    fn record_lighting_outcome(&self, outcome: LightingApplyOutcome) {
        self.state
            .native_lighting
            .write()
            .expect("rwlock poisoned")
            .outcome = Some(outcome);
    }

    fn update_battery_authorization(&self, authorization: &str) {
        let status = self
            .state
            .cpu_privilege
            .read()
            .expect("rwlock poisoned")
            .status
            .clone();
        let mut state = self.state.inner.write().expect("rwlock poisoned");
        state.caps.battery_limit_authorization = authorization.to_string();
        apply_battery_privilege_to_caps(&mut state.caps, &status);
    }

    async fn refresh_privileged_status(&self) -> rog_core::PrivilegedStatus {
        // GetCapabilities/GetApiVersion are deliberately non-authorizing. Refreshing
        // readiness here may activate the system service, but must never show a
        // PolicyKit prompt merely because Lighting was opened.
        let status = privileged_client::probe().await;
        let privilege = {
            let mut privilege = self.state.cpu_privilege.write().expect("rwlock poisoned");
            let cpu_helper_ready = status.privileged_helper_reachable
                && status.privileged_helper_compatible
                && status.polkit_available
                && status
                    .privileged_categories_available
                    .contains(&rog_core::PrivilegedCategory::Cpu);
            privilege.status = status.clone();
            privilege.authorization = match status.authorization_state {
                rog_core::AuthorizationState::Authorized => CpuAuthorization::Authorized,
                rog_core::AuthorizationState::Denied => CpuAuthorization::Denied,
                rog_core::AuthorizationState::Unavailable => CpuAuthorization::Unavailable,
                rog_core::AuthorizationState::NotChecked if cpu_helper_ready => {
                    CpuAuthorization::Required
                }
                rog_core::AuthorizationState::NotChecked => CpuAuthorization::Unavailable,
            };
            privilege.clone()
        };
        let helper_category_ready = |category| {
            status.privileged_helper_reachable
                && status.privileged_helper_compatible
                && status.polkit_available
                && status.privileged_categories_available.contains(&category)
        };
        let fan_helper_ready = helper_category_ready(rog_core::PrivilegedCategory::Fans);
        let fan_authorization = {
            let mut authorization = self
                .state
                .fan_authorization
                .write()
                .expect("rwlock poisoned");
            if !fan_helper_ready {
                *authorization = "unavailable".to_string();
            } else if authorization.as_str() == "unavailable" {
                *authorization = "not_checked".to_string();
            }
            authorization.clone()
        };
        let lighting_helper_ready = helper_category_ready(rog_core::PrivilegedCategory::Lighting);
        {
            let mut authorization = self
                .state
                .lighting_authorization
                .write()
                .expect("rwlock poisoned");
            if !lighting_helper_ready {
                *authorization = "unavailable".to_string();
            } else if authorization.as_str() == "unavailable" {
                *authorization = "not_checked".to_string();
            }
        }
        let mut state = self.state.inner.write().expect("rwlock poisoned");
        apply_cpu_privilege_to_caps(&mut state.cpu_caps, &privilege);
        apply_fan_privilege_to_state(&mut state.fan_state, &status, &fan_authorization);
        let fan_caps = state.fan_state.caps.clone();
        apply_fan_caps_to_device_caps(&mut state.caps, &fan_caps);
        apply_battery_privilege_to_caps(&mut state.caps, &status);
        status
    }

    async fn set_sysfs_keyboard_brightness(
        &self,
        keyboard: &KbdBacklightSysfs,
        brightness: u32,
    ) -> rog_core::RogResult<()> {
        let result = with_lighting_privileged_fallback(
            || keyboard.set_brightness(brightness),
            || privileged_client::set_keyboard_backlight_brightness(brightness),
        )
        .await;
        let authorization = match &result {
            Ok(CpuWriteSource::Direct) => "not_required",
            Ok(CpuWriteSource::Privileged) => "authorized",
            Err(rog_core::RogError::PermissionDenied(_)) => "denied",
            Err(rog_core::RogError::TemporarilyUnavailable(_)) => "unavailable",
            _ => "not_checked",
        };
        *self
            .state
            .lighting_authorization
            .write()
            .expect("rwlock poisoned") = authorization.to_string();
        let status = self
            .state
            .cpu_privilege
            .read()
            .expect("rwlock poisoned")
            .status
            .clone();
        self.state
            .inner
            .write()
            .expect("rwlock poisoned")
            .caps
            .kbd_backlight_access = lighting_access_with_privilege(
            self.aura
                .as_ref()
                .is_some_and(AuraProvider::can_set_brightness),
            self.kbd_backlight.as_ref(),
            &status,
            authorization,
        );
        result.map(|_| ())
    }

    fn apply_lighting_privilege_to_state(&self, state: &mut LightingState) {
        let status = self
            .state
            .cpu_privilege
            .read()
            .expect("rwlock poisoned")
            .status
            .clone();
        let authorization = self
            .state
            .lighting_authorization
            .read()
            .expect("rwlock poisoned")
            .clone();
        let aura_brightness_writable = self
            .aura
            .as_ref()
            .is_some_and(AuraProvider::can_set_brightness);
        apply_lighting_write_access(
            state,
            self.kbd_backlight.as_ref(),
            aura_brightness_writable,
            &status,
            &authorization,
        );
        if state.backend_kind == LightingBackendKind::NativeAuraHid {
            let supported_count = self
                .native_aura_hid
                .devices
                .iter()
                .filter(|device| device.protocol.is_some())
                .count();
            let (alias_present, alias_matches) = native_aura_alias_state(&self.native_aura_hid);
            if supported_count != 1 || !alias_present || !alias_matches {
                mark_native_aura_unavailable(
                    state,
                    native_aura_readiness_reason(
                        supported_count,
                        false,
                        status.privileged_helper_compatible,
                        status
                            .privileged_categories_available
                            .contains(&rog_core::PrivilegedCategory::Lighting),
                        status.polkit_available,
                        alias_present,
                        alias_matches,
                    ),
                );
                return;
            }
            let readiness = native_aura_readiness_reason(
                supported_count,
                false,
                status.privileged_helper_compatible,
                status
                    .privileged_categories_available
                    .contains(&rog_core::PrivilegedCategory::Lighting),
                status.polkit_available,
                alias_present,
                alias_matches,
            );
            if readiness == rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON {
                state.status = rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON.to_string();
                return;
            }
        }
        if state.direct_writable && state.backend == "sysfs-led" {
            state.status = "sysfs_direct_writable".to_string();
        } else if state.privileged_writable {
            state.fallback_reason = Some(
                if state.backend_kind == LightingBackendKind::NativeAuraHid {
                    "Native Aura RGB and keyboard brightness use high-level, PolicyKit-authorized privileged operations."
                    .to_string()
                } else {
                    "The verified asusd API does not provide this brightness write, so Apply may use the approved privileged ASUS keyboard LED fallback."
                    .to_string()
                },
            );
            if state.authorization == "denied" {
                state.status = "authorization_denied".to_string();
            } else if state.authorization_required {
                state.status = "authorization_required".to_string();
            } else if matches!(
                state.last_apply_outcome,
                Some(LightingApplyOutcome::AcceptedNoReadback)
            ) {
                state.status = "write_accepted_no_readback".to_string();
            } else {
                state.status = if state.backend_kind == LightingBackendKind::NativeAuraHid {
                    "native_hid_privileged_writable"
                } else {
                    "sysfs_privileged_writable"
                }
                .to_string();
            }
        } else if !state.direct_writable {
            state.status = lighting_unavailable_status(&status).to_string();
        }
    }

    async fn lighting_to_dbus(&self) -> Option<HashMap<String, OwnedValue>> {
        // Re-probe so a newly installed/fixed system service becomes usable
        // without restarting the session daemon. This does not authorize a write.
        let privileged_status = self.refresh_privileged_status().await;
        if let Some(aura) = &self.aura {
            match aura.read_state().await {
                Ok(mut state) => {
                    state.last_apply_outcome = self
                        .state
                        .native_lighting
                        .read()
                        .expect("rwlock poisoned")
                        .outcome
                        .clone();
                    self.merge_sysfs_brightness(&mut state);
                    self.apply_lighting_privilege_to_state(&mut state);
                    let diagnostics = self.lighting_diagnostics(Some(&state), None);
                    return Some(lighting_state_to_dbus(
                        &state,
                        &diagnostics,
                        &privileged_status,
                    ));
                }
                Err(e) => {
                    let error = e.to_string();
                    let diagnostics = self.lighting_diagnostics(None, Some(error.as_str()));
                    if let Some(mut state) = self.sysfs_lighting_state() {
                        self.apply_lighting_privilege_to_state(&mut state);
                        state.status = "aura_backend_error".to_string();
                        state.last_error = Some(format!("Aura backend read failed: {error}"));
                        return Some(lighting_state_to_dbus(
                            &state,
                            &diagnostics,
                            &privileged_status,
                        ));
                    }
                    return Some(lighting_state_to_dbus(
                        &LightingState {
                            backend: "asusd-aura".to_string(),
                            backend_kind: LightingBackendKind::AsusdAura,
                            capabilities: LightingCaps {
                                backend: LightingBackendKind::AsusdAura,
                                supports_brightness: aura.supports_brightness(),
                                supports_rgb: aura.supports_rgb(),
                                supported_modes: aura.supported_modes_hint(),
                                writable: aura.supports_rgb()
                                    || aura.can_set_mode()
                                    || aura.can_set_brightness(),
                                ..LightingCaps::default()
                            },
                            device: aura.endpoint_tag(),
                            brightness: None,
                            max_brightness: None,
                            mode: None,
                            supports_brightness: aura.supports_brightness(),
                            supports_modes: aura.can_set_mode()
                                || !aura.supported_modes_hint().is_empty(),
                            supported_modes: aura.supported_modes_hint(),
                            supports_rgb: aura.supports_rgb(),
                            supports_speed: aura.supports_speed(),
                            supported_speeds: Vec::new(),
                            supported_zones: aura.supported_zones(),
                            writable: aura.supports_rgb()
                                || aura.can_set_mode()
                                || aura.can_set_brightness(),
                            direct_writable: aura.supports_rgb()
                                || aura.can_set_mode()
                                || aura.can_set_brightness(),
                            privileged_writable: false,
                            authorization_required: false,
                            authorization: "not_required".to_string(),
                            fallback_reason: None,
                            rgb: None,
                            secondary_rgb: None,
                            speed: None,
                            direction: None,
                            active_zone: None,
                            status: "backend_error".to_string(),
                            last_error: Some(format!("Aura backend read failed: {error}")),
                            last_apply_outcome: Some(LightingApplyOutcome::Failed(error)),
                        },
                        &diagnostics,
                        &privileged_status,
                    ));
                }
            }
        }

        if self.native_aura_hid_supported() {
            let mut state = self.native_hid_lighting_state();
            self.merge_sysfs_brightness(&mut state);
            self.apply_lighting_privilege_to_state(&mut state);
            let diagnostics = self.lighting_diagnostics(Some(&state), None);
            return Some(lighting_state_to_dbus(
                &state,
                &diagnostics,
                &privileged_status,
            ));
        }

        self.sysfs_lighting_state().map(|mut state| {
            self.apply_lighting_privilege_to_state(&mut state);
            let diagnostics = self.lighting_diagnostics(Some(&state), None);
            lighting_state_to_dbus(&state, &diagnostics, &privileged_status)
        })
    }

    fn lighting_diagnostics(
        &self,
        state: Option<&LightingState>,
        aura_state_error: Option<&str>,
    ) -> LightingDiagnostics {
        let mut diagnostics = build_lighting_diagnostics(
            self.kbd_backlight.as_ref(),
            self.kbd_backlight_detected,
            self.kbd_backlight_probe_error.as_deref(),
            self.aura.as_ref(),
            &self.aura_probe_diagnostics,
            state,
            aura_state_error,
        );
        let status = self
            .state
            .cpu_privilege
            .read()
            .expect("rwlock poisoned")
            .status
            .clone();
        let authorization = self
            .state
            .lighting_authorization
            .read()
            .expect("rwlock poisoned")
            .clone();
        if let Some(keyboard) = self.kbd_backlight.as_ref() {
            let direct = self
                .aura
                .as_ref()
                .is_some_and(AuraProvider::can_set_brightness)
                || keyboard.can_set_brightness();
            let privileged = !direct
                && authorization != "unavailable"
                && keyboard.privileged_write_approved()
                && lighting_helper_ready(&status);
            diagnostics.keyboard_backlight_direct_writable = direct;
            diagnostics.keyboard_backlight_privileged_writable = privileged;
            diagnostics.keyboard_backlight_writable = direct || privileged;
            diagnostics.keyboard_backlight_authorization_required =
                privileged && authorization != "authorized";
            diagnostics.keyboard_backlight_authorization = if direct {
                "not_required".to_string()
            } else if privileged {
                authorization
            } else {
                "unavailable".to_string()
            };
            if privileged {
                diagnostics.permission_warning = Some(
                    "Administrator access required to change keyboard lighting; Apply starts the normal PolicyKit flow."
                        .to_string(),
                );
            }
        }
        if let Some(reason) = state.and_then(|state| state.fallback_reason.clone()) {
            diagnostics.fallback_reason = Some(reason);
        }
        self.native_aura_hid.populate_diagnostics(&mut diagnostics);
        apply_native_hid_diagnostics_selection(
            &mut diagnostics,
            self.aura_probe_diagnostics.service_detected,
            self.native_aura_hid_identity_supported(),
        );
        let supported_count = self
            .native_aura_hid
            .devices
            .iter()
            .filter(|device| device.protocol.is_some())
            .count();
        let (alias_present, alias_matches) = native_aura_alias_state(&self.native_aura_hid);
        diagnostics.helper_api_version = status
            .privileged_helper_compatible
            .then_some(PRIVILEGED_API_VERSION);
        diagnostics.helper_expected_api_version = Some(PRIVILEGED_API_VERSION);
        diagnostics.helper_compatible = status.privileged_helper_compatible;
        diagnostics.helper_lighting_category_available = status
            .privileged_categories_available
            .contains(&rog_core::PrivilegedCategory::Lighting);
        diagnostics.polkit_available = status.polkit_available;
        diagnostics.aura_alias_present = alias_present;
        diagnostics.aura_alias_matches_selected_device = alias_matches;
        diagnostics.physical_validation_recorded = G615JM_PHYSICAL_VALIDATION_RECORDED;
        diagnostics.native_write_readiness = native_aura_readiness_reason(
            supported_count,
            diagnostics.asusd_service_detected,
            diagnostics.helper_compatible,
            diagnostics.helper_lighting_category_available,
            diagnostics.polkit_available,
            alias_present,
            alias_matches,
        )
        .to_string();
        diagnostics
    }

    fn native_aura_hid_supported(&self) -> bool {
        !self.aura_probe_diagnostics.service_detected && self.native_aura_hid_identity_supported()
    }

    fn native_aura_hid_identity_supported(&self) -> bool {
        self.native_aura_hid
            .devices
            .iter()
            .any(|device| device.protocol.is_some())
    }

    fn native_hid_lighting_state(&self) -> LightingState {
        let runtime = self
            .state
            .native_lighting
            .read()
            .expect("rwlock poisoned")
            .clone();
        let caps = g615jm_lighting_caps();
        let device = self
            .native_aura_hid
            .devices
            .iter()
            .find(|device| device.protocol.is_some())
            .and_then(|device| device.diagnostics.product_name.clone())
            .unwrap_or_else(|| "ASUS ROG Keyboard".to_string());
        let request = runtime.request.as_ref();
        LightingState {
            backend: "native-aura-hid".to_string(),
            backend_kind: LightingBackendKind::NativeAuraHid,
            capabilities: caps.clone(),
            device,
            brightness: None,
            max_brightness: None,
            mode: request.map(|request| request.mode.clone()),
            supports_brightness: false,
            supports_modes: true,
            supported_modes: caps.supported_modes.clone(),
            supports_rgb: caps.supports_rgb,
            rgb: request.and_then(|request| request.primary_rgb),
            secondary_rgb: request.and_then(|request| request.secondary_rgb),
            supports_speed: true,
            supported_speeds: caps
                .supported_speeds
                .iter()
                .map(LightingSpeed::label)
                .collect(),
            speed: request.and_then(|request| request.speed.clone()),
            direction: request.and_then(|request| request.direction.clone()),
            supported_zones: Vec::new(),
            active_zone: None,
            writable: false,
            direct_writable: false,
            privileged_writable: false,
            authorization_required: false,
            authorization: "unavailable".to_string(),
            fallback_reason: Some(
                "Native Aura RGB writes are disabled pending supervised physical validation; sysfs keyboard brightness remains independent."
                    .to_string(),
            ),
            status: rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON.to_string(),
            last_error: None,
            last_apply_outcome: runtime.outcome,
        }
    }

    fn merge_sysfs_brightness(&self, state: &mut LightingState) {
        if state.brightness.is_some() && state.max_brightness.is_some() {
            return;
        }
        let Some(kbd) = &self.kbd_backlight else {
            return;
        };
        if state.brightness.is_none() {
            state.brightness = kbd.read_brightness().ok();
        }
        if state.max_brightness.is_none() {
            state.max_brightness = Some(kbd.max_brightness());
        }
        state.supports_brightness = true;
        state.capabilities.supports_brightness = true;
        state.capabilities.max_brightness = Some(kbd.max_brightness());
        state.writable |= kbd.can_set_brightness();
    }

    fn sysfs_lighting_state(&self) -> Option<LightingState> {
        let kbd = self.kbd_backlight.as_ref()?;
        let brightness = kbd.read_brightness().ok()?;
        let mode = if brightness == 0 {
            LightingMode::Off
        } else {
            LightingMode::Static
        };

        Some(LightingState {
            backend: "sysfs-led".to_string(),
            backend_kind: LightingBackendKind::SysfsLed,
            capabilities: LightingCaps {
                backend: LightingBackendKind::SysfsLed,
                supports_brightness: true,
                max_brightness: Some(kbd.max_brightness()),
                supported_modes: vec![LightingMode::Off, LightingMode::Static],
                writable: kbd.can_set_brightness(),
                ..LightingCaps::default()
            },
            device: kbd.led_name().to_string(),
            brightness: Some(brightness),
            max_brightness: Some(kbd.max_brightness()),
            mode: Some(mode),
            supports_brightness: true,
            supports_modes: true,
            supported_modes: vec![LightingMode::Off, LightingMode::Static],
            supports_rgb: false,
            rgb: None,
            secondary_rgb: None,
            supports_speed: false,
            supported_speeds: Vec::new(),
            speed: None,
            direction: None,
            supported_zones: Vec::new(),
            active_zone: None,
            writable: kbd.can_set_brightness(),
            direct_writable: kbd.can_set_brightness(),
            privileged_writable: false,
            authorization_required: false,
            authorization: if kbd.can_set_brightness() {
                "not_required".to_string()
            } else {
                "unavailable".to_string()
            },
            fallback_reason: Some(
                "The verified asusd Aura API is unavailable; keyboard brightness uses sysfs."
                    .to_string(),
            ),
            status: "rgb_unsupported".to_string(),
            last_error: None,
            last_apply_outcome: self
                .state
                .native_lighting
                .read()
                .expect("rwlock poisoned")
                .outcome
                .clone(),
        })
    }
}

fn native_aura_alias_state(scan: &AuraHidScan) -> (bool, bool) {
    let alias = Path::new("/dev/rog-helper-aura");
    let alias_present = std::fs::symlink_metadata(alias).is_ok();
    let supported = scan
        .devices
        .iter()
        .filter(|device| device.protocol.is_some())
        .collect::<Vec<_>>();
    let alias_matches = supported.len() == 1
        && std::fs::canonicalize(alias)
            .ok()
            .zip(
                std::fs::canonicalize(
                    Path::new("/dev").join(&supported[0].diagnostics.hidraw_name),
                )
                .ok(),
            )
            .is_some_and(|(alias_target, selected_target)| alias_target == selected_target);
    (alias_present, alias_matches)
}

fn apply_native_hid_diagnostics_selection(
    diagnostics: &mut LightingDiagnostics,
    asusd_selected: bool,
    native_supported: bool,
) {
    let selected = select_lighting_backend(
        asusd_selected,
        native_supported,
        diagnostics.keyboard_backlight_detected,
    );
    if selected == LightingBackendKind::AsusdAura {
        if native_supported {
            diagnostics.probe_errors.push(
                "Verified native Aura HID is suppressed because the verified asusd Aura backend owns the preferred control path."
                    .to_string(),
            );
        }
        return;
    }
    if selected == LightingBackendKind::NativeAuraHid {
        let caps = g615jm_lighting_caps();
        diagnostics.selected_backend_kind = LightingBackendKind::NativeAuraHid;
        diagnostics.capabilities = caps.clone();
        diagnostics.supports_argb = false;
        diagnostics.supports_zones = false;
        diagnostics.supports_per_key = false;
        diagnostics.supports_rgb = caps.supports_rgb;
        diagnostics.rgb_backend_detected = true;
        diagnostics.rgb_backend_name = Some("native-aura-hid".to_string());
        diagnostics.supports_modes = true;
        diagnostics.supported_modes = caps
            .supported_modes
            .iter()
            .map(LightingMode::label)
            .collect();
        diagnostics.supports_speed = true;
        diagnostics.supported_speeds = caps
            .supported_speeds
            .iter()
            .map(LightingSpeed::label)
            .collect();
        diagnostics.supported_zones.clear();
        diagnostics.active_backend = "native-aura-hid".to_string();
        diagnostics.fallback_reason = Some(
            "Native Aura was detected and recognized; RGB writes are disabled pending supervised physical validation. Sysfs remains the keyboard brightness fallback."
                .to_string(),
        );
        diagnostics.unavailable_reason = None;
        diagnostics.recommended_action = None;
    } else if diagnostics.native_aura_hid_detected {
        diagnostics.recommended_action = Some(
            "An ASUS HID device was detected but its exact protocol/interface/descriptor contract is unsupported; include this report when requesting support."
                .to_string(),
        );
    }
}

fn select_lighting_backend(
    verified_asusd: bool,
    verified_native_hid: bool,
    sysfs_brightness: bool,
) -> LightingBackendKind {
    if verified_asusd {
        LightingBackendKind::AsusdAura
    } else if verified_native_hid {
        LightingBackendKind::NativeAuraHid
    } else if sysfs_brightness {
        LightingBackendKind::SysfsLed
    } else {
        LightingBackendKind::None
    }
}

fn lighting_state_to_dbus(
    state: &LightingState,
    diagnostics: &LightingDiagnostics,
    privileged_status: &rog_core::PrivilegedStatus,
) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    m.insert(
        dbus_keys::lighting::BACKEND.to_string(),
        ov(state.backend.clone()),
    );
    m.insert(
        dbus_keys::lighting::BACKEND_KIND.to_string(),
        ov(state.backend_kind.as_str().to_string()),
    );
    m.insert(
        dbus_keys::lighting::DEVICE.to_string(),
        ov(state.device.clone()),
    );
    m.insert(
        dbus_keys::lighting::BRIGHTNESS.to_string(),
        OwnedValue::from(state.brightness.unwrap_or(0) as u64),
    );
    m.insert(
        dbus_keys::lighting::MAX_BRIGHTNESS.to_string(),
        OwnedValue::from(state.max_brightness.unwrap_or(0) as u64),
    );
    m.insert(
        dbus_keys::lighting::CAN_SET.to_string(),
        OwnedValue::from(state.writable),
    );
    m.insert(
        dbus_keys::lighting::WRITABLE.to_string(),
        OwnedValue::from(state.writable),
    );
    m.insert(
        dbus_keys::lighting::DIRECT_WRITABLE.to_string(),
        OwnedValue::from(state.direct_writable),
    );
    m.insert(
        dbus_keys::lighting::PRIVILEGED_WRITABLE.to_string(),
        OwnedValue::from(state.privileged_writable),
    );
    m.insert(
        dbus_keys::lighting::AUTHORIZATION_REQUIRED.to_string(),
        OwnedValue::from(state.authorization_required),
    );
    m.insert(
        dbus_keys::lighting::AUTHORIZATION.to_string(),
        ov(state.authorization.clone()),
    );
    m.insert(
        dbus_keys::lighting::PRIVILEGED_HELPER_INSTALLED.to_string(),
        OwnedValue::from(privileged_status.privileged_helper_installed),
    );
    m.insert(
        dbus_keys::lighting::PRIVILEGED_HELPER_REACHABLE.to_string(),
        OwnedValue::from(privileged_status.privileged_helper_reachable),
    );
    m.insert(
        dbus_keys::lighting::PRIVILEGED_HELPER_COMPATIBLE.to_string(),
        OwnedValue::from(privileged_status.privileged_helper_compatible),
    );
    m.insert(
        dbus_keys::lighting::POLKIT_AVAILABLE.to_string(),
        OwnedValue::from(privileged_status.polkit_available),
    );
    m.insert(
        dbus_keys::lighting::PRIVILEGED_LIGHTING_CATEGORY_AVAILABLE.to_string(),
        OwnedValue::from(
            privileged_status
                .privileged_categories_available
                .contains(&rog_core::PrivilegedCategory::Lighting),
        ),
    );
    m.insert(
        dbus_keys::lighting::WRITE_PATH_READY.to_string(),
        OwnedValue::from(state.direct_writable || state.privileged_writable),
    );
    if let Some(mode) = state.mode_label() {
        m.insert(dbus_keys::lighting::MODE.to_string(), ov(mode));
    }
    m.insert(
        dbus_keys::lighting::SUPPORTED_MODES.to_string(),
        ov(state.supported_mode_labels()),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTS_BRIGHTNESS.to_string(),
        OwnedValue::from(state.supports_brightness),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTS_MODES.to_string(),
        OwnedValue::from(state.supports_modes),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTS_RGB.to_string(),
        OwnedValue::from(state.supports_rgb),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTS_ARGB.to_string(),
        OwnedValue::from(state.capabilities.supports_argb),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTS_ZONES.to_string(),
        OwnedValue::from(state.capabilities.supports_zones),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTS_PER_KEY.to_string(),
        OwnedValue::from(state.capabilities.supports_per_key),
    );
    if let Some(rgb) = state.rgb {
        m.insert(dbus_keys::lighting::RGB_HEX.to_string(), ov(rgb.to_hex()));
    }
    if let Some(rgb) = state.secondary_rgb {
        m.insert(
            dbus_keys::lighting::SECONDARY_RGB_HEX.to_string(),
            ov(rgb.to_hex()),
        );
    }
    m.insert(
        dbus_keys::lighting::SUPPORTS_SPEED.to_string(),
        OwnedValue::from(state.supports_speed),
    );
    m.insert(
        dbus_keys::lighting::SUPPORTED_SPEEDS.to_string(),
        ov(state.supported_speeds.clone()),
    );
    if let Some(speed) = &state.speed {
        m.insert(dbus_keys::lighting::SPEED.to_string(), ov(speed.label()));
    }
    m.insert(
        dbus_keys::lighting::SUPPORTED_DIRECTIONS.to_string(),
        ov(state
            .capabilities
            .supported_directions
            .iter()
            .map(LightingDirection::label)
            .collect::<Vec<_>>()),
    );
    if let Some(direction) = &state.direction {
        m.insert(
            dbus_keys::lighting::DIRECTION.to_string(),
            ov(direction.label()),
        );
    }
    m.insert(
        dbus_keys::lighting::SUPPORTED_ZONES.to_string(),
        ov(state.supported_zones.clone()),
    );
    if let Some(zone) = &state.active_zone {
        m.insert(
            dbus_keys::lighting::ACTIVE_ZONE.to_string(),
            ov(zone.label()),
        );
    }
    if let Some(outcome) = &state.last_apply_outcome {
        let outcome = match outcome {
            LightingApplyOutcome::Verified => "verified".to_string(),
            LightingApplyOutcome::AcceptedNoReadback => "accepted_no_readback".to_string(),
            LightingApplyOutcome::Failed(message) => format!("failed: {message}"),
            LightingApplyOutcome::Other(value) => value.clone(),
        };
        m.insert(dbus_keys::lighting::APPLY_OUTCOME.to_string(), ov(outcome));
        let last_action = match &state.last_apply_outcome {
            Some(LightingApplyOutcome::Verified) => "Lighting write verified by the backend.",
            Some(LightingApplyOutcome::AcceptedNoReadback) => {
                "Command accepted by keyboard backend."
            }
            Some(LightingApplyOutcome::Failed(_)) => "Lighting apply failed.",
            Some(LightingApplyOutcome::Other(_)) => "Lighting action completed.",
            None => unreachable!("outcome was matched above"),
        };
        m.insert(
            dbus_keys::lighting::LAST_ACTION.to_string(),
            ov(last_action.to_string()),
        );
    }
    m.insert(
        dbus_keys::lighting::STATUS.to_string(),
        ov(state.status.clone()),
    );
    if let Some(error) = &state.last_error {
        m.insert(
            dbus_keys::lighting::LAST_ERROR.to_string(),
            ov(error.clone()),
        );
    }
    m.insert(
        dbus_keys::lighting::DIAGNOSTICS_SUMMARY.to_string(),
        ov(diagnostics.summary_line()),
    );
    m.insert(
        dbus_keys::lighting::DIAGNOSTICS_DETAILS.to_string(),
        ov(diagnostics.to_report_text()),
    );
    if let Some(reason) = &diagnostics.fallback_reason {
        m.insert(
            dbus_keys::lighting::FALLBACK_REASON.to_string(),
            ov(reason.clone()),
        );
    }
    if let Some(reason) = &state.fallback_reason {
        m.entry(dbus_keys::lighting::FALLBACK_REASON.to_string())
            .or_insert_with(|| ov(reason.clone()));
    }
    if let Some(reason) = &diagnostics.unavailable_reason {
        m.insert(
            dbus_keys::lighting::UNAVAILABLE_REASON.to_string(),
            ov(reason.clone()),
        );
    }
    if let Some(warning) = &diagnostics.permission_warning {
        m.insert(
            dbus_keys::lighting::PERMISSION_WARNING.to_string(),
            ov(warning.clone()),
        );
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_cache_rejects_changed_mounts_geometry_and_disconnected_namespace() {
        let original = rog_core::StorageTopology {
            namespace: "nvme0n1".into(),
            capacity_bytes: 8192,
            partitions: vec![rog_core::PartitionInfo {
                id: "partition".into(),
                number: 1,
                start_bytes: 4096,
                length_bytes: 4096,
                ..rog_core::PartitionInfo::default()
            }],
            ..rog_core::StorageTopology::default()
        };
        assert!(same_raw_topology(
            std::slice::from_ref(&original),
            std::slice::from_ref(&original)
        ));
        let mut changed = original.clone();
        changed.partitions[0].mount_points.push("/boot".into());
        assert!(!same_raw_topology(
            std::slice::from_ref(&original),
            &[changed]
        ));
        let mut changed = original.clone();
        changed.partitions[0].start_bytes = 512;
        assert!(!same_raw_topology(
            std::slice::from_ref(&original),
            &[changed]
        ));
        assert!(!same_raw_topology(std::slice::from_ref(&original), &[]));
    }

    struct FakeAutomationBackend {
        profile: std::sync::Mutex<PerformanceProfile>,
        limit: std::sync::Mutex<BatteryLimitPercent>,
        apply_profile: bool,
        apply_limit: bool,
        fail_profile_read_after_write: bool,
        profile_writes: std::sync::atomic::AtomicUsize,
        limit_writes: std::sync::atomic::AtomicUsize,
    }

    impl Default for FakeAutomationBackend {
        fn default() -> Self {
            Self {
                profile: std::sync::Mutex::new(PerformanceProfile::Balanced),
                limit: std::sync::Mutex::new(BatteryLimitPercent(80)),
                apply_profile: false,
                apply_limit: false,
                fail_profile_read_after_write: false,
                profile_writes: std::sync::atomic::AtomicUsize::new(0),
                limit_writes: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl ApprovedAutomationBackend for FakeAutomationBackend {
        async fn read_platform_profile(&self) -> Result<PerformanceProfile, String> {
            if self.fail_profile_read_after_write && self.profile_writes.load(Ordering::Relaxed) > 0
            {
                return Err("fake readback failure".into());
            }
            Ok(self.profile.lock().unwrap().clone())
        }
        async fn prepare_platform_profile_write<'a>(
            &'a self,
            profile: PerformanceProfile,
        ) -> Result<PreparedAutomationWrite<'a>, String> {
            let current = &self.profile;
            let write_count = &self.profile_writes;
            let apply = self.apply_profile;
            Ok(Box::pin(async move {
                write_count.fetch_add(1, Ordering::Relaxed);
                if apply {
                    *current.lock().unwrap() = profile;
                }
                Ok(())
            }))
        }
        async fn read_battery_limit(&self) -> Result<BatteryLimitPercent, String> {
            Ok(*self.limit.lock().unwrap())
        }
        async fn prepare_battery_limit_write<'a>(
            &'a self,
            limit: BatteryLimitPercent,
        ) -> Result<PreparedAutomationWrite<'a>, String> {
            let current = &self.limit;
            let write_count = &self.limit_writes;
            let apply = self.apply_limit;
            Ok(Box::pin(async move {
                write_count.fetch_add(1, Ordering::Relaxed);
                if apply {
                    *current.lock().unwrap() = limit;
                }
                Ok(())
            }))
        }
    }

    #[tokio::test]
    async fn approved_applier_confirms_only_backend_readback_and_avoids_duplicate_writes() {
        let gate = Mutex::new(());
        let backend = FakeAutomationBackend {
            apply_profile: true,
            ..FakeAutomationBackend::default()
        };
        let desired = PerformanceProfile::Turbo;
        let applied = apply_profile_component(&backend, &gate, desired.clone(), || Ok(())).await;
        assert_eq!(applied.state, "confirmed");
        let unchanged = apply_profile_component(&backend, &gate, desired, || Ok(())).await;
        assert_eq!(unchanged.state, "unchanged_confirmed");
        assert_eq!(backend.profile_writes.load(Ordering::Relaxed), 1);

        let no_op = FakeAutomationBackend::default();
        let outcome =
            apply_battery_limit_component(&no_op, &gate, BatteryLimitPercent(90), || Ok(())).await;
        assert_eq!(outcome.state, "failed");
        assert_eq!(no_op.limit_writes.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn preflight_invalidation_after_readback_prevents_the_write() {
        let backend = FakeAutomationBackend::default();
        let gate = Mutex::new(());
        let checks = std::cell::Cell::new(0);
        let outcome = apply_profile_component(&backend, &gate, PerformanceProfile::Turbo, || {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                Ok(())
            } else {
                Err("generation changed".into())
            }
        })
        .await;
        assert_eq!(outcome.state, "blocked");
        assert_eq!(backend.profile_writes.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn write_intent_lock_orders_final_preflight_before_concurrent_invalidation() {
        let gate = Arc::new(Mutex::new(()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let (start_tx, start_rx) = std::sync::mpsc::channel();
        let (trying_tx, trying_rx) = std::sync::mpsc::channel();
        let invalidation_gate = gate.clone();
        let invalidation_events = events.clone();
        let invalidator = std::thread::spawn(move || {
            start_rx.recv().unwrap();
            trying_tx.send(()).unwrap();
            let _guard = invalidation_gate.lock().unwrap();
            invalidation_events.lock().unwrap().push("invalidated");
        });

        let write_events = events.clone();
        let prepared: PreparedAutomationWrite<'_> = Box::pin(async move {
            write_events.lock().unwrap().push("write_started");
            Ok(())
        });
        let result = with_automation_write_gate(
            &gate,
            || {
                start_tx.send(()).unwrap();
                trying_rx.recv().unwrap();
                Ok(())
            },
            prepared,
        )
        .await;
        assert!(result.is_ok());
        invalidator.join().unwrap();
        assert_eq!(*events.lock().unwrap(), ["write_started", "invalidated"]);
    }

    #[tokio::test]
    async fn started_backend_write_is_not_dropped_when_configuration_changes() {
        let gate = Arc::new(Mutex::new(()));
        let valid = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let task_gate = gate.clone();
        let task_valid = valid.clone();
        let task_started = started.clone();
        let task_completed = completed.clone();
        let task_checks = checks.clone();
        let task = tokio::spawn(async move {
            let prepared: PreparedAutomationWrite<'_> = Box::pin(async move {
                task_started.store(true, Ordering::Release);
                release_rx.await.map_err(|error| error.to_string())?;
                task_completed.store(true, Ordering::Release);
                Ok(())
            });
            with_automation_write_gate(
                &task_gate,
                || {
                    task_checks.fetch_add(1, Ordering::Relaxed);
                    task_valid
                        .load(Ordering::Acquire)
                        .then_some(())
                        .ok_or_else(|| "configuration invalidated".into())
                },
                prepared,
            )
            .await
        });

        while !started.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        {
            let _guard = gate.lock().unwrap();
            valid.store(false, Ordering::Release);
        }
        release_tx.send(()).unwrap();
        assert!(task.await.unwrap().is_ok());
        assert!(completed.load(Ordering::Acquire));
        assert_eq!(checks.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn invalidation_during_proxy_preparation_prevents_the_dbus_write() {
        let gate = Arc::new(Mutex::new(()));
        let valid = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (preparing_tx, preparing_rx) = tokio::sync::oneshot::channel();
        let (prepared_tx, prepared_rx) = tokio::sync::oneshot::channel();
        let task_gate = gate.clone();
        let task_valid = valid.clone();
        let task_writes = writes.clone();
        let task = tokio::spawn(async move {
            preparing_tx.send(()).unwrap();
            prepared_rx.await.unwrap();
            let prepared: PreparedAutomationWrite<'_> = Box::pin(async move {
                task_writes.fetch_add(1, Ordering::Relaxed);
                Ok(())
            });
            with_automation_write_gate(
                &task_gate,
                || {
                    task_valid
                        .load(Ordering::Acquire)
                        .then_some(())
                        .ok_or_else(|| "configuration invalidated during proxy preparation".into())
                },
                prepared,
            )
            .await
        });

        preparing_rx.await.unwrap();
        {
            let _guard = gate.lock().unwrap();
            valid.store(false, Ordering::Release);
        }
        prepared_tx.send(()).unwrap();
        let result = task.await.unwrap();
        assert!(result.unwrap_err().contains("preflight"));
        assert_eq!(writes.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn backend_write_success_without_readback_is_not_confirmation() {
        let backend = FakeAutomationBackend {
            apply_profile: true,
            fail_profile_read_after_write: true,
            ..FakeAutomationBackend::default()
        };
        let gate = Mutex::new(());
        let result =
            apply_profile_component(&backend, &gate, PerformanceProfile::Turbo, || Ok(())).await;
        assert_eq!(result.state, "failed");
        assert!(result.detail.contains("readback failed"));
    }

    #[tokio::test]
    async fn partial_preset_result_preserves_confirmed_and_failed_components() {
        let backend = FakeAutomationBackend {
            apply_profile: true,
            apply_limit: false,
            ..FakeAutomationBackend::default()
        };
        let gate = Mutex::new(());
        let profile =
            apply_profile_component(&backend, &gate, PerformanceProfile::Turbo, || Ok(())).await;
        let limit =
            apply_battery_limit_component(&backend, &gate, BatteryLimitPercent(90), || Ok(()))
                .await;
        assert_eq!(profile.state, "confirmed");
        assert_eq!(limit.state, "failed");
        assert_eq!(backend.profile_writes.load(Ordering::Relaxed), 1);
        assert_eq!(backend.limit_writes.load(Ordering::Relaxed), 1);
    }

    struct FakeUpower(rog_providers::upower::UPowerStatus);

    #[test]
    fn generated_profile_ids_are_safe_and_distinct() {
        let first = new_profile_id();
        let second = new_profile_id();
        assert_ne!(first, second);
        assert!(first.starts_with("profile-"));
        assert!(first
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));
    }

    #[test]
    fn automation_components_are_exported_as_optional_nested_status_maps() {
        let outcomes = vec![ComponentOutcome {
            component: "battery_charge_limit",
            state: "failed",
            detail: "readback mismatch".into(),
        }];
        let wire = component_results_to_dbus(&outcomes);
        assert!(wire.contains_key(dbus_keys::state::AUTOMATION_COMPONENT_BATTERY_LIMIT));
        assert!(wire.contains_key(dbus_keys::state::AUTOMATION_COMPONENT_RESULTS));
    }

    #[test]
    fn daemon_retry_scheduler_waits_five_seconds_before_second_component_attempt() {
        let profile = NamedProfile {
            schema_version: rog_core::PROFILE_SCHEMA_VERSION,
            id: "mobile".into(),
            name: "Mobile".into(),
            settings: ProfileSettings {
                platform_profile: Some(PerformanceProfile::Turbo),
                ..ProfileSettings::default()
            },
            future_fields: Default::default(),
        };
        let mut runtime = AutomationRetryRuntime::default();
        let state = runtime.components.entry("platform_profile").or_default();
        assert!(state.ready_for("platform_profile:Turbo", PowerSource::Battery, 4, 100,));
        state.started();
        state.failed_at(100);
        assert!(!retry_components_due(
            &mut runtime,
            &profile,
            PowerSource::Battery,
            4,
            5_099,
        ));
        assert!(retry_components_due(
            &mut runtime,
            &profile,
            PowerSource::Battery,
            4,
            5_100,
        ));
    }

    #[test]
    fn profile_confirmation_never_substitutes_requested_state_for_failed_readback() {
        let mut current = Some(PerformanceProfile::Silent);
        let requested = PerformanceProfile::Turbo;
        assert!(confirm_profile_readback(
            &mut current,
            &requested,
            Err(rog_core::RogError::TransientFailure(
                "readback unavailable".into()
            )),
        )
        .is_err());
        assert_eq!(current, None);
        assert!(confirm_profile_readback(
            &mut current,
            &requested,
            Ok(PerformanceProfile::Balanced)
        )
        .is_err());
        assert_eq!(current, Some(PerformanceProfile::Balanced));
        assert!(confirm_profile_readback(&mut current, &requested, Ok(requested.clone())).is_ok());
        assert_eq!(current, Some(requested));
    }

    #[test]
    fn automation_selects_source_rule_and_reports_missing_saved_preset() {
        let preferences = rog_core::AutomationPreferences {
            ac_profile_id: Some("quiet".into()),
            battery_profile_id: Some("mobile".into()),
            ..rog_core::AutomationPreferences::default()
        };
        assert_eq!(
            selected_automation_profile_id(&preferences, PowerSource::Ac),
            Some("quiet")
        );
        assert_eq!(
            selected_automation_profile_id(&preferences, PowerSource::Battery),
            Some("mobile")
        );
        assert!(automation_profile(&AppConfig::default(), "mobile").is_none());
    }

    #[test]
    fn battery_threshold_requires_fresh_physical_source_and_selects_presets_independently() {
        let preferences = rog_core::AutomationPreferences {
            enabled: true,
            battery_profile_id: Some("mobile".into()),
            ac_profile_id: Some("quiet".into()),
            battery_recovery_profile_id: Some("balanced".into()),
            battery_threshold_percent: Some(25),
            battery_return_threshold_percent: Some(80),
            ..rog_core::AutomationPreferences::default()
        };
        let mut policy = PolicyState::new(PolicyConfig { debounce_ms: 5_000 });
        policy.set_enabled(true);
        assert!(policy
            .observe_power_source_with_battery_threshold(0, Some(PowerSource::Battery), true)
            .is_empty());
        assert!(policy
            .observe_power_source_with_battery_threshold(5_000, Some(PowerSource::Battery), true)
            .is_empty());
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.power_source = Some(PowerSource::Battery);
        telemetry.battery_percent = Some(20.0);
        assert!(
            battery_threshold_action(&mut policy, 5_000, &preferences, &telemetry, false)
                .is_empty()
        );
        assert!(
            battery_threshold_action(&mut policy, 5_000, &preferences, &telemetry, true).is_empty()
        );
        assert_eq!(
            battery_threshold_action(&mut policy, 10_000, &preferences, &telemetry, true),
            vec![PolicyAction::ApplyFor(PowerSource::Battery)]
        );
        assert_eq!(
            selected_automation_profile_id(&preferences, PowerSource::Battery),
            Some("mobile")
        );
        telemetry.battery_percent = Some(81.0);
        assert!(
            battery_threshold_action(&mut policy, 11_000, &preferences, &telemetry, true)
                .is_empty()
        );
        assert_eq!(
            battery_threshold_action(&mut policy, 16_000, &preferences, &telemetry, true),
            vec![PolicyAction::ApplyRecovery]
        );
        assert_eq!(
            selected_automation_profile_for_action(&preferences, PolicyAction::ApplyRecovery),
            Some("balanced")
        );
    }

    #[test]
    fn automation_skips_privileged_writes_and_risky_components_without_prompting() {
        assert!(battery_automation_requires_authorization(
            "power_supply_sysfs",
            false
        ));
        assert!(!battery_automation_requires_authorization(
            "power_supply_sysfs",
            true
        ));
        assert!(!battery_automation_requires_authorization("asusd", false));

        let settings = ProfileSettings {
            gpu_mode: Some(GpuMode::Dedicated),
            fan_controls: std::collections::BTreeMap::from([(
                rog_core::ProfileFanRole::Cpu,
                rog_core::ProfileFanControl::Auto,
            )]),
            lighting: Some(rog_core::ProfileLighting {
                effect: "static".into(),
                ..rog_core::ProfileLighting::default()
            }),
            ..ProfileSettings::default()
        };
        let skipped = automation_skipped_components(&settings);
        assert_eq!(skipped.len(), 3);
        assert!(skipped.iter().any(|item| item.contains("GPU")));
        assert!(skipped.iter().any(|item| item.contains("fan")));
        assert!(skipped.iter().any(|item| item.contains("lighting")));
    }

    #[test]
    fn partial_automation_failure_remains_an_error_even_when_other_fields_are_blocked() {
        let results = vec![
            "platform profile applied and read back".into(),
            "failed: battery limit readback did not match".into(),
        ];
        assert_eq!(automation_result_state(&results, true), "error");
        assert_eq!(automation_result_state(&[], true), "blocked");
    }

    #[test]
    fn stale_automation_completion_keeps_readback_without_restoring_old_preset() {
        let mut status = AutomationRuntimeStatus {
            state: "monitoring",
            last_transition_ms: None,
            last_profile_id: None,
            pending_profile_id: None,
            component_results: Vec::new(),
            source_freshness: "fresh".into(),
            retry_status: "not scheduled; automation rules changed".into(),
            explanation: String::new(),
            last_result: String::new(),
        };
        record_stale_automation_completion(
            &mut status,
            &["platform profile applied and read back".into()],
        );
        assert_eq!(status.state, "monitoring");
        assert_eq!(status.last_profile_id, None);
        assert_eq!(status.pending_profile_id, None);
        assert_eq!(status.component_results[0].state, "confirmed");
        assert!(status.retry_status.contains("stale operation"));

        status.state = "manual_override";
        status.retry_status = "cancelled by manual override".into();
        status.explanation = "Paused by the user.".into();
        record_stale_automation_completion(
            &mut status,
            &["platform profile applied and read back".into()],
        );
        assert_eq!(status.state, "manual_override");
        assert_eq!(status.retry_status, "cancelled by manual override");
        assert_eq!(status.explanation, "Paused by the user.");
        assert_eq!(status.component_results[0].state, "confirmed");
        assert!(status.last_result.contains("stale configuration"));

        status.state = "applying";
        status.retry_status = "new operation in progress".into();
        record_stale_automation_completion(&mut status, &["old result".into()]);
        assert_eq!(status.state, "applying");
        assert_eq!(status.retry_status, "new operation in progress");
    }

    fn value_as_str(map: &HashMap<String, OwnedValue>, key: &str) -> String {
        map.get(key)
            .and_then(|value| <&str>::try_from(value).ok())
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn owned_curve_reconciliation_only_drops_channels_confirmed_auto() {
        let mut cpu = FanInfo::read_only_from_telemetry(
            0,
            &FanTelemetry {
                stable_id: "fixture:fan1".to_string(),
                hwmon_device: "asus".to_string(),
                hwmon_path: "fixture".to_string(),
                input_path: "fixture/fan1_input".to_string(),
                raw_label: Some("cpu_fan".to_string()),
                display_label: "CPU Fan".to_string(),
                rpm: Some(2_000),
                source: "fixture/fan1_input".to_string(),
                sampled_at_ms: 1,
                freshness: "fresh".to_string(),
                telemetry_available: true,
                telemetry_reason: "fresh_numeric".to_string(),
            },
        );
        cpu.id = "asus-wmi:cpu".to_string();
        cpu.curve_readback = Some(rog_core::FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: Vec::new(),
            },
            raw_pwm: Vec::new(),
            enable_mode: 2,
        });
        let mut gpu = FanInfo {
            id: "asus-wmi:gpu".to_string(),
            ..cpu.clone()
        };
        gpu.curve_readback.as_mut().unwrap().enable_mode = 1;
        let owned = vec!["asus-wmi:cpu".to_string(), "asus-wmi:gpu".to_string()];

        assert_eq!(
            unresolved_owned_fan_curves(&owned, &[cpu.clone()]),
            vec!["asus-wmi:gpu".to_string()]
        );
        assert_eq!(
            unresolved_owned_fan_curves(&owned, &[cpu.clone(), gpu]),
            vec!["asus-wmi:gpu".to_string()]
        );
        cpu.curve_readback.as_mut().unwrap().enable_mode = 0;
        assert!(
            unresolved_owned_fan_curves(&["asus-wmi:cpu".to_string()], &[cpu.clone()])
                .contains(&"asus-wmi:cpu".to_string())
        );
        cpu.curve_readback.as_mut().unwrap().enable_mode = 2;
        assert_eq!(
            unresolved_owned_fan_curves(&owned, &[cpu]),
            vec!["asus-wmi:gpu".to_string()]
        );
    }

    #[test]
    fn fan_recovery_is_not_reported_as_restored_without_owned_auto_readback() {
        let owned = vec!["asus-wmi:cpu".to_string()];
        let mut cpu = FanInfo::read_only_from_telemetry(
            0,
            &FanTelemetry {
                stable_id: "asus-wmi:cpu".to_string(),
                hwmon_device: "asus".to_string(),
                hwmon_path: "fixture".to_string(),
                input_path: "fixture/fan1_input".to_string(),
                raw_label: Some("cpu_fan".to_string()),
                display_label: "CPU Fan".to_string(),
                rpm: Some(2_000),
                source: "fixture/fan1_input".to_string(),
                sampled_at_ms: 1,
                freshness: "fresh".to_string(),
                telemetry_available: true,
                telemetry_reason: "source_freshness_verified".to_string(),
            },
        );
        cpu.curve_readback = Some(rog_core::FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: Vec::new(),
            },
            raw_pwm: Vec::new(),
            enable_mode: 1,
        });

        assert!(!fan_recovery_confirmed(&[], &[cpu.clone()]));
        assert!(!fan_recovery_confirmed(&owned, &[cpu.clone()]));
        cpu.curve_readback.as_mut().unwrap().enable_mode = 2;
        assert!(fan_recovery_confirmed(&owned, &[cpu]));
    }

    #[test]
    fn fan_safety_requires_fresh_rpm_for_every_owned_channel() {
        let owned = vec!["asus-wmi:cpu".to_string()];
        let mut cpu = FanInfo::read_only_from_telemetry(
            0,
            &FanTelemetry {
                stable_id: "asus-wmi:cpu".to_string(),
                hwmon_device: "asus".to_string(),
                hwmon_path: "fixture".to_string(),
                input_path: "fixture/fan1_input".to_string(),
                raw_label: Some("cpu_fan".to_string()),
                display_label: "CPU Fan".to_string(),
                rpm: Some(2_000),
                source: "fixture/fan1_input".to_string(),
                sampled_at_ms: 1,
                freshness: "fresh".to_string(),
                telemetry_available: true,
                telemetry_reason: "source_freshness_verified".to_string(),
            },
        );

        assert!(fan_safety_sensor_missing(&owned, &[]));
        assert!(!fan_safety_sensor_missing(&owned, &[cpu.clone()]));
        cpu.telemetry_reason = "numeric_source_age_unknown".to_string();
        assert!(fan_safety_sensor_missing(&owned, &[cpu.clone()]));
        cpu.telemetry_reason = "source_freshness_verified".to_string();
        cpu.freshness = "stale".to_string();
        assert!(fan_safety_sensor_missing(&owned, &[cpu.clone()]));
        cpu.freshness = "fresh".to_string();
        cpu.current_rpm = None;
        assert!(fan_safety_sensor_missing(&owned, &[cpu]));
    }

    #[test]
    fn fan_safety_requires_valid_role_temperature_for_every_owned_curve() {
        let cpu = vec!["asus-wmi:cpu".to_string()];
        let gpu = vec!["asus-wmi:gpu".to_string()];
        let mid = vec!["asus-wmi:mid".to_string()];
        assert!(fan_safety_temperature_missing(&cpu, None, Some(55.0)));
        assert!(fan_safety_temperature_missing(&gpu, Some(55.0), None));
        assert!(!fan_safety_temperature_missing(&cpu, Some(55.0), None));
        assert!(fan_safety_temperature_missing(&mid, Some(55.0), Some(45.0)));
        assert!(fan_safety_temperature_missing(
            &cpu,
            Some(f32::NAN),
            Some(55.0)
        ));
        assert!(fan_safety_temperature_missing(&cpu, Some(-1.0), None));
    }

    fn rows_from_value(value: &OwnedValue) -> Vec<HashMap<String, OwnedValue>> {
        Vec::<HashMap<String, OwnedValue>>::try_from(value.clone()).expect("rows should decode")
    }

    #[test]
    fn privileged_status_map_exposes_required_diagnostics() {
        use dbus_keys::privileged_status as keys;

        let status = rog_core::PrivilegedStatus {
            system_bus_connected: true,
            privileged_helper_installed: true,
            privileged_helper_reachable: true,
            privileged_helper_compatible: true,
            privileged_helper_version: Some("0.2.2".to_string()),
            polkit_available: true,
            authorization_backend: "polkit".to_string(),
            authorization_state: rog_core::AuthorizationState::Denied,
            privileged_categories_available: vec![rog_core::PrivilegedCategory::Cpu],
        };
        let map = privileged_status_to_dbus(&status);

        assert_eq!(
            map.get(keys::HELPER_INSTALLED)
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(value_as_str(&map, keys::AUTHORIZATION_STATE), "denied");
        assert_eq!(
            map.get(keys::CATEGORIES_AVAILABLE)
                .cloned()
                .and_then(|value| Vec::<String>::try_from(value).ok()),
            Some(vec!["cpu".to_string()])
        );
    }

    #[test]
    fn battery_fallback_keeps_operation_authorization_separate_from_cpu_probe() {
        let mut caps = DeviceCaps::unknown();
        caps.has_charge_limit = true;
        caps.battery_limit_backend = "power_supply_sysfs".to_string();
        caps.battery_limit_direct_write = false;
        let status = rog_core::PrivilegedStatus {
            system_bus_connected: true,
            privileged_helper_installed: true,
            privileged_helper_reachable: true,
            privileged_helper_compatible: true,
            privileged_helper_version: Some("0.4.0".to_string()),
            polkit_available: true,
            authorization_backend: "polkit".to_string(),
            authorization_state: rog_core::AuthorizationState::Denied,
            privileged_categories_available: vec![rog_core::PrivilegedCategory::Battery],
        };

        apply_battery_privilege_to_caps(&mut caps, &status);

        assert!(caps.battery_limit_privileged_write);
        assert_eq!(caps.battery_limit_authorization, "required");
        assert_eq!(
            caps.charge_limit_access.status,
            FeatureAccessState::Available
        );
        assert!(caps.charge_limit_access.reason.contains("Apply"));
    }

    #[test]
    fn cpu_privilege_projection_is_refreshable_after_initial_classification() {
        let mut caps = CpuCaps::unknown();
        caps.control_access.push(CpuControlAccess {
            kind: rog_core::CpuControlKind::Governor,
            status: CpuAccessState::PermissionDenied,
            reason: "fixture".to_string(),
            direct_write: false,
            privileged_write: false,
            authorization: CpuAuthorization::NotApplicable,
            paths: Vec::new(),
        });
        let ready = rog_core::PrivilegedStatus {
            system_bus_connected: true,
            privileged_helper_installed: true,
            privileged_helper_reachable: true,
            privileged_helper_compatible: true,
            privileged_helper_version: Some("0.4.0".to_string()),
            polkit_available: true,
            authorization_backend: "polkit".to_string(),
            authorization_state: rog_core::AuthorizationState::NotChecked,
            privileged_categories_available: vec![rog_core::PrivilegedCategory::Cpu],
        };

        apply_cpu_privilege_to_caps(
            &mut caps,
            &CpuPrivilegeState {
                status: ready.clone(),
                authorization: CpuAuthorization::Required,
            },
        );
        assert_eq!(
            caps.control_access[0].status,
            CpuAccessState::AuthorizationRequired
        );

        apply_cpu_privilege_to_caps(
            &mut caps,
            &CpuPrivilegeState {
                status: ready,
                authorization: CpuAuthorization::Denied,
            },
        );
        assert_eq!(
            caps.control_access[0].status,
            CpuAccessState::AuthorizationDenied
        );
    }

    #[test]
    fn caps_to_dbus_emits_feature_access_status_and_reason_keys() {
        let mut caps = DeviceCaps::unknown();
        caps.profile_access = FeatureAvailability::new(
            FeatureAccessState::MissingBackend,
            "Install and start asusd to enable performance profiles.",
        );
        caps.charge_limit_access = FeatureAvailability::new(
            FeatureAccessState::TemporarilyUnavailable,
            "Charge-limit control needs asusd, but the system backend could not be reached right now.",
        );
        caps.gpu_mode_access = FeatureAvailability::new(
            FeatureAccessState::Unsupported,
            "supergfxd is available, but this machine does not expose switchable GPU modes.",
        );
        caps.gpu_backend = "supergfxd".to_string();
        caps.gpu_supported_modes = vec!["Hybrid".to_string(), "Integrated".to_string()];
        caps.gpu_external_authorization = "external_service".to_string();
        caps.gpu_switch_state = GpuSwitchState::LogoutRequired;
        caps.gpu_switch_hint = "Logout required to complete the pending GPU switch.".to_string();
        caps.requires_logout_for_gpu_switch = true;
        caps.kbd_backlight_access = FeatureAvailability::new(
            FeatureAccessState::PermissionDenied,
            "Keyboard backlight is detected, but writes are blocked for the current user.",
        );

        let map = caps_to_dbus(&caps);

        for (prefix, status, reason) in [
            (
                dbus_keys::PROFILE_ACCESS_PREFIX,
                "missing_backend",
                "Install and start asusd to enable performance profiles.",
            ),
            (
                dbus_keys::CHARGE_LIMIT_ACCESS_PREFIX,
                "temporarily_unavailable",
                "Charge-limit control needs asusd, but the system backend could not be reached right now.",
            ),
            (
                dbus_keys::GPU_MODE_ACCESS_PREFIX,
                "unsupported",
                "supergfxd is available, but this machine does not expose switchable GPU modes.",
            ),
            (
                dbus_keys::KBD_BACKLIGHT_ACCESS_PREFIX,
                "permission_denied",
                "Keyboard backlight is detected, but writes are blocked for the current user.",
            ),
        ] {
            assert_eq!(
                value_as_str(&map, &dbus_keys::feature_access_status_key(prefix)),
                status
            );
            assert_eq!(
                value_as_str(&map, &dbus_keys::feature_access_reason_key(prefix)),
                reason
            );
        }
        assert_eq!(
            value_as_str(&map, dbus_keys::caps::GPU_BACKEND),
            "supergfxd"
        );
        assert_eq!(
            value_as_str(&map, dbus_keys::caps::GPU_SWITCH_STATE),
            "logout_required"
        );
        assert_eq!(
            map.get(dbus_keys::caps::GPU_SUPPORTED_MODES)
                .cloned()
                .and_then(|value| Vec::<String>::try_from(value).ok()),
            Some(vec!["Hybrid".to_string(), "Integrated".to_string()])
        );
        assert_eq!(
            map.get(dbus_keys::caps::REQUIRES_LOGOUT_FOR_GPU_SWITCH)
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
    }

    #[test]
    fn consolidated_matrix_preserves_external_daemons_and_battery_fallback_boundary() {
        let mut caps = DeviceCaps::unknown();
        caps.has_charge_limit = true;
        caps.battery_limit_backend = "power_supply_sysfs".to_string();
        caps.battery_limit_privileged_write = true;
        caps.battery_limit_authorization = "required".to_string();
        caps.has_gpu_modes = true;
        caps.gpu_backend = "supergfxd".to_string();
        caps.has_profiles = true;
        let mut state = AppState::new(caps, TelemetrySnapshot::empty_now(0));
        state.cpu_caps.control_access = vec![CpuControlAccess {
            kind: rog_core::CpuControlKind::Governor,
            status: CpuAccessState::AuthorizationRequired,
            reason: "administrator authorization required".to_string(),
            direct_write: false,
            privileged_write: true,
            authorization: CpuAuthorization::Required,
            paths: Vec::new(),
        }];

        let map = caps_with_control_matrix_to_dbus(&state, None);
        let rows = rows_from_value(
            map.get(dbus_keys::caps::CONTROL_PRIVILEGE_MATRIX)
                .expect("matrix"),
        );
        let row = |operation: &str| {
            rows.iter()
                .find(|row| value_as_str(row, "operation") == operation)
                .expect("operation row")
        };

        assert_eq!(
            value_as_str(row("governor"), "access"),
            "authorization_required"
        );
        assert_eq!(
            value_as_str(row("battery_charge_limit"), "access"),
            "authorization_required"
        );
        assert_eq!(
            value_as_str(row("gpu_mode"), "existing_system_daemon"),
            "supergfxd"
        );
        assert_eq!(
            row("gpu_mode")
                .get("privileged_fallback_appropriate")
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
        assert_eq!(
            value_as_str(row("performance_profile"), "existing_system_daemon"),
            "asusd"
        );
        for field in [
            "feature_supported",
            "mapping_verified",
            "telemetry_available",
            "direct_writable",
            "privileged_helper_ready",
            "authorization_state",
            "can_apply",
            "reason",
        ] {
            assert!(row("governor").contains_key(field), "missing {field}");
        }
    }

    #[test]
    fn native_aura_matrix_keeps_writes_unavailable_pending_physical_validation() {
        let mut caps = DeviceCaps::unknown();
        caps.has_aura = true;
        caps.lighting_backend = "native-aura-hid".to_string();
        let mut state = AppState::new(caps, TelemetrySnapshot::empty_now(0));
        state.caps.kbd_backlight_access =
            FeatureAvailability::new(FeatureAccessState::Available, "native Aura is available");
        let mut lighting = LightingDiagnostics::unknown();
        lighting.native_write_readiness =
            rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON.to_string();
        lighting.helper_compatible = true;
        lighting.helper_lighting_category_available = true;
        lighting.polkit_available = true;
        lighting.aura_alias_present = true;
        lighting.aura_alias_matches_selected_device = true;
        lighting.native_aura_hid_devices = vec![rog_core::LightingHidDeviceDiagnostics {
            supported: true,
            ..Default::default()
        }];
        let rows = control_privilege_matrix(&state, Some(&lighting));
        let row = rows
            .iter()
            .find(|row| value_as_str(row, "operation") == "aura_rgb_and_modes")
            .expect("Aura row");

        assert_eq!(value_as_str(row, "current_backend"), "native-aura-hid");
        assert_eq!(value_as_str(row, "existing_system_daemon"), "none");
        assert_eq!(value_as_str(row, "access"), "unavailable");
        assert_eq!(
            row.get("privileged_fallback_appropriate")
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            row.get("privileged_helper_ready")
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            row.get("can_apply")
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
    }

    #[test]
    fn battery_helper_denial_and_unavailability_remain_distinct() {
        let denied = map_privileged_battery_error(rog_core::PrivilegedError::new(
            rog_core::PrivilegedErrorCode::NotAuthorized,
            "denied",
        ));
        assert!(matches!(denied, rog_core::RogError::PermissionDenied(_)));

        let unavailable = map_privileged_battery_error(rog_core::PrivilegedError::new(
            rog_core::PrivilegedErrorCode::BackendFailure,
            "missing",
        ));
        assert!(matches!(
            unavailable,
            rog_core::RogError::TemporarilyUnavailable(_)
        ));
    }

    #[test]
    fn supergfx_available_probe_uses_reported_modes_and_transition_state() {
        let probe = SupergfxCaps {
            raw_supported_modes: vec!["Hybrid".to_string(), "Integrated".to_string()],
            requires_reboot_hint: false,
            switch_state: GpuSwitchState::Ready,
            switch_hint: "supergfxd reports that no GPU transition action is pending.".to_string(),
        };
        let mut caps = DeviceCaps::unknown();

        apply_supergfx_probe_to_caps(&mut caps, &probe);

        assert_eq!(caps.gpu_backend, "supergfxd");
        assert_eq!(caps.gpu_supported_modes, probe.raw_supported_modes);
        assert_eq!(caps.gpu_switch_state, GpuSwitchState::Ready);
        assert!(caps.has_gpu_modes);
        assert!(caps.gpu_mode_access.is_available());
        assert_eq!(caps.gpu_external_authorization, "external_service");
    }

    #[test]
    fn missing_supergfx_is_a_missing_backend_not_a_root_requirement() {
        let mut caps = DeviceCaps::unknown();
        apply_supergfx_unavailable_to_caps(&mut caps, false);

        assert_eq!(caps.gpu_backend, "none");
        assert_eq!(caps.gpu_switch_state, GpuSwitchState::Unavailable);
        assert_eq!(
            caps.gpu_mode_access.status,
            FeatureAccessState::MissingBackend
        );
        assert!(caps
            .gpu_mode_access
            .reason
            .contains("running ROG Helper as root would not"));
    }

    #[test]
    fn pending_gpu_transition_is_unavailable_until_logout_or_reboot() {
        let mut caps = DeviceCaps::unknown();
        caps.gpu_backend = "supergfxd".to_string();
        caps.has_gpu_modes = true;
        caps.gpu_supported_modes = vec!["Hybrid".to_string()];
        apply_gpu_switch_status_to_caps(
            &mut caps,
            &SupergfxSwitchStatus {
                state: GpuSwitchState::RebootRequired,
                hint: "Reboot required to complete the pending GPU switch.".to_string(),
            },
        );

        assert_eq!(
            caps.gpu_mode_access.status,
            FeatureAccessState::TemporarilyUnavailable
        );
        assert!(caps.requires_reboot_for_gpu_switch);
        assert!(caps.gpu_switch_state.blocks_new_switch());
    }

    #[test]
    fn fresh_daemon_probe_reconstructs_gpu_state_without_persisted_assumptions() {
        let probe = SupergfxCaps {
            raw_supported_modes: vec!["Vfio".to_string()],
            requires_reboot_hint: true,
            switch_state: GpuSwitchState::LogoutRequired,
            switch_hint: "Logout required to complete the pending GPU switch.".to_string(),
        };
        let mut before_restart = DeviceCaps::unknown();
        let mut after_restart = DeviceCaps::unknown();
        apply_supergfx_probe_to_caps(&mut before_restart, &probe);
        apply_supergfx_probe_to_caps(&mut after_restart, &probe);

        assert_eq!(before_restart.gpu_backend, after_restart.gpu_backend);
        assert_eq!(
            before_restart.gpu_supported_modes,
            after_restart.gpu_supported_modes
        );
        assert_eq!(
            before_restart.gpu_switch_state,
            after_restart.gpu_switch_state
        );
        assert_eq!(
            before_restart.gpu_mode_access.status,
            after_restart.gpu_mode_access.status
        );
    }

    #[test]
    fn gpu_requests_preserve_exact_supergfx_modes() {
        assert_eq!(
            parse_gpu_mode_request("Vfio").unwrap(),
            GpuMode::Other("Vfio".to_string())
        );
        assert!(parse_gpu_mode_request("model-guessed-mode").is_err());
    }

    #[test]
    fn fan_caps_to_dbus_keeps_read_and_write_capabilities_separate() {
        let mut caps = FanCaps::from_fans(&[]);
        caps.fan_curve_readable = true;
        caps.fan_curve_writable = false;
        caps.fan_mapping_confidence = rog_core::FanMappingConfidence::HardwareLabel;

        let map = fan_caps_to_dbus(&caps);

        assert_eq!(
            map.get("fan_curve_readable")
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get("fan_curve_writable")
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
        assert_eq!(
            value_as_str(&map, "fan_mapping_confidence"),
            "hardware_label"
        );
    }

    #[test]
    fn helper_readiness_never_promotes_unverified_fan_writes() {
        let telemetry = FanTelemetry {
            stable_id: "fixture:fan1".to_string(),
            hwmon_device: "asus".to_string(),
            hwmon_path: "fixture".to_string(),
            input_path: "fixture/fan1_input".to_string(),
            raw_label: Some("cpu_fan".to_string()),
            display_label: "CPU Fan".to_string(),
            rpm: Some(2000),
            source: "fixture/fan1_input".to_string(),
            sampled_at_ms: 1,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        };
        let mut fan = FanInfo::read_only_from_telemetry(0, &telemetry);
        fan.id = "asus-wmi:cpu".to_string();
        fan.pwm_endpoint_verified = true;
        fan.supports_curve = true;
        fan.supports_auto = true;
        fan.fan_write_policy = rog_core::FanWritePolicyDecision {
            state: rog_core::FanWriteSupportState::Unverified,
            reason: "no_matching_record".to_string(),
            explanation: "no approved physical validation record".to_string(),
            abi_detected: true,
            curve_readable: true,
            backend_writable: true,
            physical_validation_recorded: false,
            custom_curve_authorized: false,
            recovery_available: true,
            ..rog_core::FanWritePolicyDecision::default()
        };
        let mut state = FanState::from_fans(vec![fan]);
        let status = rog_core::PrivilegedStatus {
            system_bus_connected: true,
            privileged_helper_installed: true,
            privileged_helper_reachable: true,
            privileged_helper_compatible: true,
            privileged_helper_version: Some("test".to_string()),
            polkit_available: true,
            authorization_backend: "polkit".to_string(),
            authorization_state: rog_core::AuthorizationState::NotChecked,
            privileged_categories_available: vec![rog_core::PrivilegedCategory::Fans],
        };

        apply_fan_privilege_to_state(&mut state, &status, "not_checked");

        let fan = &state.fans[0];
        assert!(!fan.controllable);
        assert!(!fan.privileged_write);
        assert_eq!(fan.authorization, "not_applicable");
        assert_eq!(fan.access_state, "unverified");
        assert!(fan.fan_write_policy.helper_ready);
        assert!(!state.caps.fan_curve_writable);
        assert!(fan.fan_write_policy.recovery_available);
    }

    #[test]
    fn fan_policy_dbus_exposes_physical_validation_and_recovery_facts() {
        let mut caps = FanCaps::from_fans(&[]);
        caps.fan_write_policy = rog_core::FanWritePolicyDecision {
            state: rog_core::FanWriteSupportState::Unverified,
            reason: "no_matching_record".to_string(),
            explanation: "no approved physical validation record".to_string(),
            abi_detected: true,
            curve_readable: true,
            backend_writable: true,
            physical_validation_recorded: false,
            custom_curve_authorized: false,
            recovery_available: true,
            minimum_duty_percent: Some(20),
            minimum_temperature_c: Some(30),
            maximum_temperature_c: Some(100),
            high_temperature_c: Some(85),
            high_temperature_minimum_duty_percent: Some(70),
            terminal_temperature_c: Some(95),
            terminal_duty_percent: Some(100),
            sensor_minimum_temperature_c: Some(5),
            ..rog_core::FanWritePolicyDecision::default()
        };

        let map = fan_caps_to_dbus(&caps);
        assert_eq!(
            value_as_str(&map, dbus_keys::fan_caps::WRITE_SUPPORT_STATE),
            "unverified"
        );
        assert_eq!(
            map.get(dbus_keys::fan_caps::CUSTOM_CURVE_AUTHORIZED)
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
        assert_eq!(
            map.get(dbus_keys::fan_caps::RECOVERY_AVAILABLE)
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get(dbus_keys::fan_caps::SENSOR_MINIMUM_TEMPERATURE_C)
                .and_then(|value| u64::try_from(value).ok()),
            Some(5)
        );
        assert_eq!(
            map.get(dbus_keys::fan_caps::HIGH_TEMPERATURE_MINIMUM_DUTY_PERCENT)
                .and_then(|value| u64::try_from(value).ok()),
            Some(70)
        );
        assert_eq!(
            map.get(dbus_keys::fan_caps::TERMINAL_DUTY_PERCENT)
                .and_then(|value| u64::try_from(value).ok()),
            Some(100)
        );
    }

    #[test]
    fn fan_curve_readback_dbus_preserves_raw_values_and_source() {
        let readback = rog_core::FanCurveReadback {
            curve: FanCurve {
                domain: FanDomain::Cpu,
                points: vec![FanPoint {
                    temp_c: 40,
                    duty_percent: 50,
                }],
            },
            raw_pwm: vec![128],
            enable_mode: 2,
        };
        let map = fan_curve_readback_to_dbus(&readback);
        assert_eq!(
            value_as_str(&map, dbus_keys::fan_curves::SOURCE),
            "backend_current"
        );
        assert_eq!(
            map.get(dbus_keys::fan_curves::ENABLE_MODE)
                .and_then(|value| u64::try_from(value).ok()),
            Some(2)
        );
        assert_eq!(
            map.get(dbus_keys::fan_curves::RAW_PWM)
                .cloned()
                .and_then(|value| Vec::<u8>::try_from(value).ok()),
            Some(vec![128])
        );
    }

    #[test]
    fn setup_status_to_dbus_emits_structured_rows() {
        let status = SetupStatus {
            checked_at_ms: 42,
            dependencies: vec![rog_core::DependencyStatus {
                kind: rog_core::DependencyKind::Asusd,
                state: rog_core::DependencyState::NotAvailable,
                summary: "No compatible API found.".to_string(),
                required_for: vec!["performance profiles".to_string()],
                evidence: vec!["systemd unit not found".to_string()],
            }],
            permissions: vec![rog_core::PermissionStatus {
                kind: rog_core::PermissionKind::CpuPolicyWrites,
                state: rog_core::PermissionState::ReadOnly,
                summary: "Writes blocked.".to_string(),
                paths: vec!["/sys/example".to_string()],
            }],
            issues: vec![rog_core::SetupIssue {
                severity: rog_core::SetupSeverity::Warning,
                title: "asusd needs attention".to_string(),
                summary: "Missing service.".to_string(),
                guidance: "See installation documentation.".to_string(),
            }],
        };

        let map = setup_status_to_dbus(&status);
        assert_eq!(
            map.get("checked_at_ms")
                .and_then(|value| u64::try_from(value).ok()),
            Some(42)
        );
        assert_eq!(
            rows_from_value(&map[dbus_keys::SETUP_DEPENDENCIES_KEY]).len(),
            1
        );
        assert_eq!(
            rows_from_value(&map[dbus_keys::SETUP_PERMISSIONS_KEY]).len(),
            1
        );
        assert_eq!(rows_from_value(&map[dbus_keys::SETUP_ISSUES_KEY]).len(), 1);
    }

    #[test]
    fn daemon_identity_reports_workspace_api_package_and_build_identity() {
        let map = daemon_info_to_dbus();

        assert_eq!(map.len(), 3);
        assert_eq!(
            map.get(dbus_keys::daemon_info::API_VERSION)
                .and_then(|value| u64::try_from(value).ok()),
            Some(u64::from(dbus_keys::DAEMON_API_VERSION))
        );
        assert_eq!(
            value_as_str(&map, dbus_keys::daemon_info::PACKAGE_VERSION),
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(
            value_as_str(&map, dbus_keys::daemon_info::BUILD_ID),
            env!("ROG_HELPER_BUILD_ID")
        );
        let decoded = rog_core::DaemonApiInfo::from_wire_fields(
            map.get(dbus_keys::daemon_info::API_VERSION)
                .and_then(|value| u64::try_from(value).ok()),
            map.get(dbus_keys::daemon_info::PACKAGE_VERSION)
                .and_then(|value| <&str>::try_from(value).ok())
                .map(str::to_owned),
            map.get(dbus_keys::daemon_info::BUILD_ID)
                .and_then(|value| <&str>::try_from(value).ok())
                .map(str::to_owned),
        )
        .expect("daemon serializer must emit decodable identity fields");
        assert!(decoded.is_compatible_with(
            dbus_keys::DAEMON_API_VERSION,
            env!("CARGO_PKG_VERSION"),
            env!("ROG_HELPER_BUILD_ID")
        ));
    }

    #[test]
    fn telemetry_to_dbus_emits_structured_fan_rows() {
        let mut telemetry = TelemetrySnapshot::empty_now(42);
        telemetry.gpu_temp_c = Some(58.0);
        telemetry.gpu_temp_collected_at_ms = Some(41);
        telemetry.gpu_usage_percent = Some(32.0);
        telemetry.gpu_vram_used_bytes = Some(2_147_483_648);
        telemetry.gpu_vram_total_bytes = Some(8_589_934_592);
        telemetry.gpu_core_clock_mhz = Some(2100);
        telemetry.gpu_memory_clock_mhz = Some(7000);
        telemetry.gpu_power_w = Some(42.5);
        telemetry.gpu_name = Some("NVIDIA Test GPU".to_string());
        telemetry.gpu_uuid = Some("GPU-test".to_string());
        telemetry.gpu_index = Some(0);
        telemetry.fan_rows.push(FanTelemetry {
            stable_id: "fixture:fan1".to_string(),
            hwmon_device: "hwmon3".to_string(),
            hwmon_path: "/sys/class/hwmon/hwmon3".to_string(),
            input_path: "/sys/class/hwmon/hwmon3/fan1_input".to_string(),
            raw_label: Some("cpu".to_string()),
            display_label: "CPU Fan".to_string(),
            rpm: Some(3210),
            source: "/sys/class/hwmon/hwmon3/fan1_input".to_string(),
            sampled_at_ms: 42,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        });

        let map = telemetry_to_dbus(&telemetry);
        assert_eq!(
            map.get("gpu_vram_total_bytes")
                .and_then(|value| u64::try_from(value).ok()),
            Some(8_589_934_592)
        );
        assert_eq!(value_as_str(&map, "gpu_name"), "NVIDIA Test GPU");
        let rows = rows_from_value(
            map.get(dbus_keys::TELEMETRY_FAN_ROWS_KEY)
                .expect("fan_rows key should exist"),
        );
        let row = rows.first().expect("fan row should exist");

        assert_eq!(
            value_as_str(row, dbus_keys::FAN_ROW_HWMON_DEVICE_KEY),
            "hwmon3"
        );
        assert_eq!(
            value_as_str(row, dbus_keys::FAN_ROW_HWMON_PATH_KEY),
            "/sys/class/hwmon/hwmon3"
        );
        assert_eq!(
            value_as_str(row, dbus_keys::FAN_ROW_INPUT_PATH_KEY),
            "/sys/class/hwmon/hwmon3/fan1_input"
        );
        assert_eq!(value_as_str(row, dbus_keys::FAN_ROW_RAW_LABEL_KEY), "cpu");
        assert_eq!(
            value_as_str(row, dbus_keys::FAN_ROW_DISPLAY_LABEL_KEY),
            "CPU Fan"
        );
        assert_eq!(u64_from_map(row, dbus_keys::FAN_ROW_RPM_KEY), Some(3210));
        assert_eq!(u64_from_map(&map, "gpu_core_clock_mhz"), Some(2100));
        assert_eq!(u64_from_map(&map, "gpu_memory_clock_mhz"), Some(7000));
    }

    #[test]
    fn telemetry_to_dbus_emits_bounded_additive_thermal_sensor_rows() {
        let mut telemetry = TelemetrySnapshot::empty_now(42);
        telemetry.gpu_temp_c = Some(63.0);
        telemetry.gpu_temp_collected_at_ms = Some(40);
        telemetry.thermal_sensors.push(rog_core::ThermalSensor {
            id: "acpi:thermal_zone0".into(),
            original_label: "x86_pkg_temp".into(),
            name: "x86_pkg_temp".into(),
            component: "unknown".into(),
            value: Some(51.0),
            unit: "°C".into(),
            provider: "thermal:ACPI thermal zone".into(),
            collected_at_ms: 42,
            last_successful_at_ms: Some(42),
            hardware_sample_age_ms: None,
            availability: "available".into(),
            identity_confidence: "unknown".into(),
            diagnostic_reason: None,
        });

        let map = telemetry_to_dbus(&telemetry);
        assert_eq!(
            u64_from_map(&map, dbus_keys::telemetry::GPU_TEMP_COLLECTED_AT_MS),
            Some(40)
        );
        let rows = rows_from_value(&map[dbus_keys::TELEMETRY_THERMAL_SENSORS_KEY]);
        assert_eq!(rows.len(), 1);
        assert_eq!(value_as_str(&rows[0], "component"), "unknown");
        assert_eq!(f64::try_from(&rows[0]["value"]).ok(), Some(51.0));
        assert!(!rows[0].contains_key("hardware_sample_age_ms"));
    }

    #[test]
    fn daemon_history_records_disappearance_resume_gap_and_reappearance() {
        let mut history = ThermalHistory::default();
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.cpu_temp_c = Some(50.0);
        update_thermal_history_selected(&mut history, &mut telemetry, 100, false, &[], &[]);

        telemetry.cpu_temp_c = None;
        update_thermal_history_selected(&mut history, &mut telemetry, 200, false, &[], &[]);

        telemetry.cpu_temp_c = Some(60.0);
        update_thermal_history_selected(&mut history, &mut telemetry, 300, true, &[], &[]);
        let cpu = telemetry
            .thermal_history
            .iter()
            .find(|series| series.sensor_id == "cpu.package")
            .unwrap();
        assert_eq!(cpu.stats.sample_count, 2);
        assert_eq!(cpu.stats.unavailable_count, 2);
        assert_eq!(cpu.points.last().unwrap().value, Some(60.0));
        assert!(cpu.points.iter().any(|point| point.value.is_none()));
    }

    #[test]
    fn history_skips_missing_boottime_and_resumes_with_an_explicit_gap() {
        let mut history = ThermalHistory::default();
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.cpu_temp_c = Some(50.0);
        record_thermal_history_at_boottime_selected(
            &mut history,
            &mut telemetry,
            Some(100),
            false,
            &[],
            &[],
        );
        telemetry.cpu_temp_c = Some(60.0);
        assert_eq!(
            record_thermal_history_at_boottime_selected(
                &mut history,
                &mut telemetry,
                None,
                false,
                &[],
                &[],
            ),
            None,
        );
        assert_eq!(history.samples("cpu.package").unwrap().len(), 1);

        assert_eq!(
            record_thermal_history_at_boottime_selected(
                &mut history,
                &mut telemetry,
                Some(300),
                true,
                &[],
                &[],
            ),
            Some(300)
        );
        let cpu = history.samples("cpu.package").unwrap();
        assert_eq!(cpu.len(), 3);
        assert_eq!(cpu[0].timestamp_ms, 100);
        assert_eq!(cpu[0].value, Some(50.0));
        assert_eq!(cpu[1].value, None);
        assert_eq!(cpu[2].timestamp_ms, 300);
        assert_eq!(cpu[2].value, Some(60.0));
    }

    #[test]
    fn history_admission_and_wire_priority_keep_cpu_gpu_under_sensor_overload() {
        let mut history = ThermalHistory::default();
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.cpu_temp_c = Some(51.0);
        telemetry.gpu_temp_c = Some(63.0);
        for index in 0..64 {
            telemetry.thermal_sensors.push(rog_core::ThermalSensor {
                id: format!("hwmon:fixture:temp{index:02}"),
                original_label: format!("temp{index}"),
                name: format!("temp{index}"),
                component: "unknown".into(),
                value: Some(index as f32),
                unit: "°C".into(),
                provider: "fixture".into(),
                collected_at_ms: 100,
                last_successful_at_ms: Some(100),
                hardware_sample_age_ms: None,
                availability: "available".into(),
                identity_confidence: "low".into(),
                diagnostic_reason: None,
            });
        }
        let selected = (0..3)
            .map(|index| format!("hwmon:fixture:temp{index:02}"))
            .collect::<Vec<_>>();
        update_thermal_history_selected(&mut history, &mut telemetry, 100, false, &selected, &[]);
        let ids = telemetry
            .thermal_history
            .iter()
            .map(|series| series.sensor_id.as_str())
            .collect::<Vec<_>>();
        assert!(ids.contains(&"cpu.package"));
        assert!(ids.contains(&"gpu.core"));
        assert_eq!(ids.len(), 5);
        assert!(selected.iter().all(|id| ids.contains(&id.as_str())));
        assert!(history.samples("hwmon:fixture:temp63").is_none());
        assert!(history.samples("cpu.package").is_some());
        assert!(history.samples("gpu.core").is_some());
    }

    fn history_fan(
        id: &str,
        rpm: Option<u32>,
        confidence: FanMappingConfidence,
        freshness: &str,
    ) -> FanInfo {
        let telemetry = FanTelemetry {
            stable_id: "hwmon:fixture:fan1".into(),
            hwmon_device: "fixture".into(),
            hwmon_path: "/sys/class/hwmon/hwmon0".into(),
            input_path: "/sys/class/hwmon/hwmon0/fan1_input".into(),
            raw_label: Some("CPU".into()),
            display_label: "CPU fan".into(),
            rpm,
            source: "fixture".into(),
            sampled_at_ms: 100,
            freshness: freshness.into(),
            telemetry_available: rpm.is_some() && freshness == "fresh",
            telemetry_reason: "fixture".into(),
        };
        let mut fan = FanInfo::read_only_from_telemetry(1, &telemetry);
        fan.id = id.into();
        fan.mapping_confidence = confidence;
        fan
    }

    fn selected_temperature(id: &str, value: f32) -> rog_core::ThermalSensor {
        rog_core::ThermalSensor {
            id: id.into(),
            original_label: "fixture temperature".into(),
            name: "fixture temperature".into(),
            component: "unknown".into(),
            value: Some(value),
            unit: "°C".into(),
            provider: "fixture".into(),
            collected_at_ms: 100,
            last_successful_at_ms: Some(100),
            hardware_sample_age_ms: None,
            availability: "available".into(),
            identity_confidence: "high".into(),
            diagnostic_reason: None,
        }
    }

    #[test]
    fn fan_history_uses_only_unique_verified_roles_and_preserves_rpm_gaps() {
        let mut history = ThermalHistory::default();
        let mut telemetry = TelemetrySnapshot::empty_now(0);
        telemetry.cpu_temp_c = Some(50.0);
        telemetry.gpu_temp_c = Some(60.0);
        let selected = (0..3)
            .map(|index| format!("hwmon:fixture:temp{index}"))
            .collect::<Vec<_>>();
        telemetry.thermal_sensors = selected
            .iter()
            .enumerate()
            .map(|(index, id)| selected_temperature(id, 45.0 + index as f32))
            .collect();
        let fans = vec![
            history_fan(
                "asus-wmi:cpu",
                Some(0),
                FanMappingConfidence::HardwareLabel,
                "fresh",
            ),
            history_fan(
                "asus-wmi:gpu",
                Some(1500),
                FanMappingConfidence::HardwareLabel,
                "fresh",
            ),
            history_fan(
                "asus-wmi:mid",
                Some(1800),
                FanMappingConfidence::HardwareLabel,
                "stale",
            ),
            history_fan(
                "hwmon:fixture:fan1",
                Some(900),
                FanMappingConfidence::HardwareLabel,
                "fresh",
            ),
        ];
        update_thermal_history_selected(&mut history, &mut telemetry, 100, false, &selected, &fans);
        assert_eq!(
            telemetry.thermal_history.len(),
            THERMAL_HISTORY_WIRE_SENSORS
        );
        let cpu_fan = telemetry
            .thermal_history
            .iter()
            .find(|series| series.sensor_id == "fan.rpm.asus-wmi:cpu")
            .unwrap();
        assert_eq!(cpu_fan.metric, ThermalHistoryMetric::FanRpm);
        assert_eq!(cpu_fan.stats.minimum, Some(0.0));
        assert_eq!(cpu_fan.stats.sample_count, 1);
        let mid_fan = telemetry
            .thermal_history
            .iter()
            .find(|series| series.sensor_id == "fan.rpm.asus-wmi:mid")
            .unwrap();
        assert_eq!(mid_fan.stats.sample_count, 0);
        assert_eq!(mid_fan.stats.unavailable_count, 1);
        assert!(!telemetry
            .thermal_history
            .iter()
            .any(|series| series.sensor_id == "hwmon:fixture:fan1"));
        assert!(!recognized_fan_rpm(&[
            fans[0].clone(),
            history_fan(
                "asus-wmi:cpu",
                Some(1000),
                FanMappingConfidence::HardwareLabel,
                "fresh"
            ),
        ])
        .contains_key("cpu"));

        update_thermal_history_selected(
            &mut history,
            &mut telemetry,
            200,
            false,
            &selected,
            &fans[1..2],
        );
        let cpu_fan = telemetry
            .thermal_history
            .iter()
            .find(|series| series.sensor_id == "fan.rpm.asus-wmi:cpu")
            .unwrap();
        assert_eq!(cpu_fan.stats.unavailable_count, 1);
    }

    #[test]
    fn thermal_history_dbus_response_caps_series_and_points_and_keeps_gaps() {
        let mut telemetry = TelemetrySnapshot::empty_now(42);
        for index in 0..THERMAL_HISTORY_WIRE_SENSORS + 1 {
            telemetry
                .thermal_history
                .push(rog_core::ThermalHistorySnapshot {
                    sensor_id: format!("sensor-{index}"),
                    metric: if index == 0 {
                        ThermalHistoryMetric::FanRpm
                    } else {
                        ThermalHistoryMetric::TemperatureCelsius
                    },
                    points: (0..THERMAL_HISTORY_WIRE_POINTS + 1)
                        .map(|point| rog_core::HistoryPoint {
                            timestamp_ms: point as u64,
                            value: (point != 3).then_some(50.0),
                            break_before: point == 4,
                        })
                        .collect(),
                    stats: rog_core::HistoryStats {
                        minimum: Some(50.0),
                        maximum: Some(50.0),
                        average: Some(50.0),
                        sample_count: THERMAL_HISTORY_WIRE_POINTS,
                        unavailable_count: 1,
                    },
                    windows: vec![rog_core::ThermalHistoryWindow {
                        range_seconds: 60,
                        stats: rog_core::HistoryStats {
                            minimum: Some(0.0),
                            maximum: Some(1500.0),
                            average: Some(750.0),
                            sample_count: 2,
                            unavailable_count: 1,
                        },
                        points: (0..THERMAL_HISTORY_WIRE_POINTS + 1)
                            .map(|point| rog_core::HistoryPoint {
                                timestamp_ms: point as u64,
                                value: (point != 3).then_some(50.0),
                                break_before: point == 4,
                            })
                            .collect(),
                    }],
                });
        }
        let map = telemetry_to_dbus(&telemetry);
        let series = rows_from_value(&map[dbus_keys::TELEMETRY_THERMAL_HISTORY_KEY]);
        assert_eq!(series.len(), THERMAL_HISTORY_WIRE_SENSORS);
        assert_eq!(value_as_str(&series[0], "metric"), "fan_rpm");
        let windows = rows_from_value(&series[0]["windows"]);
        assert_eq!(u64_from_map(&windows[0], "range_seconds"), Some(60));
        assert_eq!(f64::try_from(&windows[0]["minimum"]).ok(), Some(0.0));
        assert_eq!(u64_from_map(&windows[0], "unavailable_count"), Some(1));
        let points = rows_from_value(&windows[0]["points"]);
        assert_eq!(points.len(), THERMAL_HISTORY_WIRE_POINTS);
        assert!(!points[3].contains_key("value"));
        assert_eq!(bool::try_from(&points[4]["break_before"]).ok(), Some(true));
    }

    #[test]
    fn telemetry_dbus_emits_bounded_advisory_diagnostic_events() {
        let mut telemetry = TelemetrySnapshot::empty_now(42);
        for timestamp_ms in 0..70 {
            telemetry
                .thermal_diagnostics
                .push(rog_core::ThermalDiagnosticEvent {
                    timestamp_ms,
                    source: "cpu.package".into(),
                    severity: "information".into(),
                    evidence: "e".repeat(300),
                    explanation: "rising trend observed".into(),
                    limitations: "not a safety limit".into(),
                });
        }
        let map = telemetry_to_dbus(&telemetry);
        let rows = rows_from_value(&map[dbus_keys::TELEMETRY_THERMAL_DIAGNOSTICS_KEY]);
        assert_eq!(rows.len(), 64);
        assert_eq!(u64_from_map(&rows[0], "timestamp_ms"), Some(6));
        assert_eq!(value_as_str(&rows[0], "source"), "cpu.package");
        assert_eq!(value_as_str(&rows[0], "evidence").chars().count(), 256);
        assert_eq!(value_as_str(&rows[0], "limitations"), "not a safety limit");
    }

    #[test]
    fn thermal_dbus_max_fixture_payload_is_bounded_and_measured() {
        use std::time::Instant;
        use zbus::zvariant::{serialized::Context, Endian};

        let mut telemetry = TelemetrySnapshot::empty_now(42);
        telemetry.gpu_temp_c = Some(58.0);
        telemetry.gpu_temp_collected_at_ms = Some(41);
        for index in 0..128 {
            telemetry.thermal_sensors.push(rog_core::ThermalSensor {
                id: format!("fixture:{index:03}"),
                original_label: "t".repeat(256),
                name: "n".repeat(256),
                component: "unknown".into(),
                value: Some(55.0),
                unit: "°C".into(),
                provider: "p".repeat(256),
                collected_at_ms: 42,
                last_successful_at_ms: Some(42),
                hardware_sample_age_ms: None,
                availability: "available".into(),
                identity_confidence: "medium".into(),
                diagnostic_reason: Some("r".repeat(256)),
            });
        }
        for index in 0..8 {
            telemetry
                .thermal_history
                .push(rog_core::ThermalHistorySnapshot {
                    sensor_id: format!("fixture:{index}"),
                    metric: ThermalHistoryMetric::TemperatureCelsius,
                    points: Vec::new(),
                    stats: rog_core::HistoryStats {
                        minimum: Some(30.0),
                        maximum: Some(100.0),
                        average: Some(55.0),
                        sample_count: 3_600,
                        unavailable_count: 12,
                    },
                    windows: (0..4)
                        .map(|window| rog_core::ThermalHistoryWindow {
                            range_seconds: [60, 300, 900, 3600][window],
                            stats: rog_core::HistoryStats {
                                minimum: Some(30.0),
                                maximum: Some(100.0),
                                average: Some(55.0),
                                sample_count: 60,
                                unavailable_count: 2,
                            },
                            points: (0..60)
                                .map(|point| rog_core::HistoryPoint {
                                    timestamp_ms: point,
                                    value: Some(55.0),
                                    break_before: point == 30,
                                })
                                .collect(),
                        })
                        .collect(),
                });
        }
        for _ in 0..64 {
            telemetry
                .thermal_diagnostics
                .push(rog_core::ThermalDiagnosticEvent {
                    timestamp_ms: 42,
                    source: "cpu.package".into(),
                    severity: "information".into(),
                    evidence: "e".repeat(256),
                    explanation: "x".repeat(256),
                    limitations: "l".repeat(256),
                });
        }

        let map = telemetry_to_dbus(&telemetry);
        let context = Context::new_dbus(Endian::Little, 0);
        let bytes = zbus::zvariant::to_bytes(context, &map).unwrap();
        let payload_size = bytes.bytes().len();
        assert!(payload_size <= 512 * 1024, "payload={payload_size}");
        let start = Instant::now();
        for _ in 0..100 {
            let encoded = telemetry_to_dbus(&telemetry);
            std::hint::black_box(zbus::zvariant::to_bytes(context, &encoded).unwrap());
        }
        eprintln!(
            "thermal max fixture D-Bus payload: {payload_size} bytes; encoder mean: {:?}",
            start.elapsed() / 100
        );
    }

    #[test]
    fn telemetry_to_dbus_encodes_battery_capacity_as_a_valid_unit_pair() {
        let mut telemetry = TelemetrySnapshot::empty_now(42);
        telemetry.battery_capacity =
            rog_core::BatteryCapacity::new(90.0, 84.2, rog_core::BatteryCapacityUnit::WattHours);

        let map = telemetry_to_dbus(&telemetry);
        assert_eq!(
            map.get(dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN)
                .and_then(|value| f64::try_from(value).ok()),
            Some(90.0)
        );
        assert!(
            (map.get(dbus_keys::telemetry::BATTERY_CAPACITY_FULL)
                .and_then(|value| f64::try_from(value).ok())
                .unwrap()
                - 84.2)
                .abs()
                < 0.0001
        );
        assert_eq!(
            value_as_str(&map, dbus_keys::telemetry::BATTERY_CAPACITY_UNIT),
            "Wh"
        );

        telemetry.battery_capacity = Some(rog_core::BatteryCapacity {
            design: 0.0,
            full_charge: 84.2,
            unit: rog_core::BatteryCapacityUnit::WattHours,
        });
        let invalid = telemetry_to_dbus(&telemetry);
        for key in [
            dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN,
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL,
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT,
        ] {
            assert!(!invalid.contains_key(key));
        }
    }

    #[test]
    fn missing_fan_source_is_retained_briefly_as_stale_unknown() {
        let fan = |stable_id: &str, sampled_at_ms: u64| FanTelemetry {
            stable_id: stable_id.to_string(),
            hwmon_device: "asus".to_string(),
            hwmon_path: "fixture".to_string(),
            input_path: format!("fixture/{stable_id}_input"),
            raw_label: Some(stable_id.to_string()),
            display_label: stable_id.to_string(),
            rpm: Some(0),
            source: format!("fixture/{stable_id}_input"),
            sampled_at_ms,
            freshness: "fresh".to_string(),
            telemetry_available: true,
            telemetry_reason: "fresh_numeric".to_string(),
        };
        let mut previous = TelemetrySnapshot::empty_now(10_000);
        previous.fan_rows = vec![fan("a", 10_000), fan("b", 10_000)];
        let mut current = TelemetrySnapshot::empty_now(11_000);
        current.fan_rows = vec![fan("b", 11_000)];

        retain_recently_missing_fan_rows(&previous, &mut current);

        assert_eq!(current.fan_rows[0].stable_id, "a");
        assert_eq!(current.fan_rows[0].rpm, None);
        assert_eq!(current.fan_rows[0].freshness, "stale");
        assert_eq!(current.fan_rows[0].telemetry_reason, "source_removed");
        assert_eq!(current.fan_rows[1].stable_id, "b");

        let mut expired = TelemetrySnapshot::empty_now(50_001);
        retain_recently_missing_fan_rows(&previous, &mut expired);
        assert!(expired.fan_rows.is_empty());
    }

    #[test]
    fn telemetry_to_dbus_omits_unavailable_optional_fields() {
        let telemetry = TelemetrySnapshot::empty_now(42);
        let map = telemetry_to_dbus(&telemetry);

        assert!(map.contains_key(dbus_keys::telemetry::TIMESTAMP_MS));
        for key in [
            dbus_keys::telemetry::GPU_TEMP_C,
            dbus_keys::telemetry::GPU_USAGE_PERCENT,
            dbus_keys::telemetry::GPU_VRAM_USED_BYTES,
            dbus_keys::telemetry::GPU_VRAM_TOTAL_BYTES,
            dbus_keys::telemetry::GPU_POWER_W,
            dbus_keys::telemetry::POWER_SOURCE,
            dbus_keys::telemetry::BATTERY_CAPACITY_DESIGN,
            dbus_keys::telemetry::BATTERY_CAPACITY_FULL,
            dbus_keys::telemetry::BATTERY_CAPACITY_UNIT,
        ] {
            assert!(
                !map.contains_key(key),
                "optional key {key} must stay absent"
            );
        }
    }

    #[test]
    fn cpu_caps_to_dbus_emits_structured_control_access_rows() {
        let mut caps = CpuCaps::unknown();
        caps.control_access.push(CpuControlAccess {
            kind: rog_core::CpuControlKind::Governor,
            status: CpuAccessState::PermissionDenied,
            reason: "Governor paths are readable but not writable by the current user.".to_string(),
            direct_write: false,
            privileged_write: false,
            authorization: CpuAuthorization::NotApplicable,
            paths: vec![CpuPathAccess {
                path: "/sys/devices/system/cpu/cpufreq/policy0/scaling_governor".to_string(),
                readable: true,
                writable: false,
            }],
        });

        let map = cpu_caps_to_dbus(&caps);
        let rows = rows_from_value(
            map.get(dbus_keys::CPU_CONTROL_ACCESS_KEY)
                .expect("control_access key should exist"),
        );
        let row = rows.first().expect("control access row should exist");

        assert_eq!(
            value_as_str(row, dbus_keys::CPU_CONTROL_KIND_KEY),
            rog_core::CpuControlKind::Governor.as_str()
        );
        assert_eq!(
            value_as_str(row, dbus_keys::CPU_CONTROL_STATUS_KEY),
            CpuAccessState::PermissionDenied.as_str()
        );
        assert_eq!(
            value_as_str(row, dbus_keys::CPU_CONTROL_REASON_KEY),
            "Governor paths are readable but not writable by the current user."
        );

        let paths = rows_from_value(
            row.get(dbus_keys::CPU_CONTROL_PATHS_KEY)
                .expect("paths key should exist"),
        );
        let path = paths.first().expect("path row should exist");
        assert_eq!(
            value_as_str(path, dbus_keys::CPU_PATH_PATH_KEY),
            "/sys/devices/system/cpu/cpufreq/policy0/scaling_governor"
        );
        assert_eq!(
            path.get(dbus_keys::CPU_PATH_READABLE_KEY)
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            path.get(dbus_keys::CPU_PATH_WRITABLE_KEY)
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
    }

    #[test]
    fn cpu_to_dbus_includes_logical_cpu_id_and_core_id_alias() {
        let mut cpu = CpuTelemetry::empty_now(7);
        cpu.per_core.push(rog_core::CpuCoreTelemetry {
            logical_cpu_id: 11,
            physical_core_index: Some(5),
            policy_id: Some(11),
            thread_index: Some(1),
            thread_count: Some(2),
            usage_percent: Some(43.5),
            current_freq_mhz: Some(4200),
            min_freq_mhz: Some(800),
            max_freq_mhz: Some(5200),
            online: true,
        });

        let map = cpu_to_dbus(&cpu);
        let rows = rows_from_value(
            map.get(dbus_keys::CPU_TELEMETRY_PER_CORE_KEY)
                .expect("per_core key should exist"),
        );
        let row = rows.first().expect("per_core row should exist");

        assert_eq!(
            row.get(dbus_keys::CPU_LOGICAL_CPU_ID_KEY)
                .and_then(|value| u64::try_from(value).ok()),
            Some(11)
        );
        assert_eq!(
            row.get(dbus_keys::CPU_CORE_ID_COMPAT_KEY)
                .and_then(|value| u64::try_from(value).ok()),
            Some(11)
        );
        assert_eq!(
            row.get(dbus_keys::CPU_PHYSICAL_CORE_INDEX_KEY)
                .and_then(|value| u64::try_from(value).ok()),
            Some(5)
        );
        assert_eq!(
            row.get(dbus_keys::CPU_POLICY_ID_KEY)
                .and_then(|value| u64::try_from(value).ok()),
            Some(11)
        );
    }

    #[test]
    fn lighting_access_prefers_verified_aura_when_available() {
        let access = lighting_access_from_backend_flags(true, false, false, false, None);

        assert_eq!(access.status, FeatureAccessState::Available);
        assert!(access.reason.contains("ASUS Aura"));
    }

    #[test]
    fn lighting_backend_selection_enforces_priority_and_conflict_suppression() {
        assert_eq!(
            select_lighting_backend(true, true, true),
            LightingBackendKind::AsusdAura
        );
        assert_eq!(
            select_lighting_backend(false, true, true),
            LightingBackendKind::NativeAuraHid
        );
        assert_eq!(
            select_lighting_backend(false, false, true),
            LightingBackendKind::SysfsLed
        );
        assert_eq!(
            select_lighting_backend(false, false, false),
            LightingBackendKind::None
        );
    }

    #[test]
    fn lighting_dbus_map_exposes_explicit_optional_capabilities() {
        let state = LightingState {
            backend: "test-verified-aura".to_string(),
            backend_kind: LightingBackendKind::AsusdAura,
            capabilities: LightingCaps {
                backend: LightingBackendKind::AsusdAura,
                supports_rgb: true,
                supports_argb: true,
                supports_zones: true,
                supported_modes: vec![LightingMode::Static],
                supported_speeds: vec![LightingSpeed::Medium],
                supported_directions: vec![LightingDirection::Right],
                writable: true,
                ..LightingCaps::default()
            },
            device: "test-endpoint".to_string(),
            brightness: None,
            max_brightness: None,
            mode: Some(LightingMode::Static),
            supports_brightness: false,
            supports_modes: true,
            supported_modes: vec![LightingMode::Static],
            supports_rgb: true,
            rgb: Some(RgbColor::new(1, 2, 3)),
            secondary_rgb: Some(RgbColor::new(4, 5, 6)),
            supports_speed: true,
            supported_speeds: vec!["Medium".to_string()],
            speed: Some(LightingSpeed::Medium),
            direction: Some(LightingDirection::Right),
            supported_zones: vec!["Keyboard".to_string()],
            active_zone: None,
            writable: true,
            direct_writable: true,
            privileged_writable: false,
            authorization_required: false,
            authorization: "not_required".to_string(),
            fallback_reason: None,
            status: "available".to_string(),
            last_error: None,
            last_apply_outcome: Some(LightingApplyOutcome::Verified),
        };

        let privileged_status = rog_core::PrivilegedStatus::unavailable(false, false);
        let map =
            lighting_state_to_dbus(&state, &LightingDiagnostics::unknown(), &privileged_status);
        assert_eq!(
            map.get("supports_brightness")
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
        assert_eq!(
            map.get("supports_modes")
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get("supports_rgb")
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get("supports_speed")
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get("rgb_hex")
                .and_then(|value| <&str>::try_from(value).ok()),
            Some("#010203")
        );
        assert_eq!(
            map.get(dbus_keys::lighting::DIRECT_WRITABLE)
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get(dbus_keys::lighting::PRIVILEGED_WRITABLE)
                .and_then(|value| bool::try_from(value).ok()),
            Some(false)
        );
        assert_eq!(
            map.get(dbus_keys::lighting::WRITE_PATH_READY)
                .and_then(|value| bool::try_from(value).ok()),
            Some(true)
        );
        assert_eq!(
            map.get(dbus_keys::lighting::LAST_ACTION)
                .and_then(|value| <&str>::try_from(value).ok()),
            Some("Lighting write verified by the backend.")
        );
    }

    #[test]
    fn lighting_access_keeps_sysfs_brightness_fallback() {
        let access = lighting_access_from_backend_flags(false, true, true, true, None);

        assert_eq!(access.status, FeatureAccessState::Available);
        assert!(access.reason.contains("sysfs LED backend"));
    }

    #[test]
    fn lighting_access_reports_unsupported_when_no_backend_exists() {
        let access = lighting_access_from_backend_flags(false, false, false, false, None);

        assert_eq!(access.status, FeatureAccessState::Unsupported);
        assert!(access.reason.contains("No keyboard lighting control"));
    }

    #[tokio::test]
    async fn direct_cpu_write_is_preferred() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let privileged_calls = AtomicUsize::new(0);
        let source = with_privileged_fallback(
            || Ok(()),
            || async {
                privileged_calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(source, CpuWriteSource::Direct);
        assert_eq!(privileged_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn permission_failure_uses_successful_privileged_write() {
        let source = with_privileged_fallback(
            || {
                Err(rog_core::RogError::PermissionDenied(
                    "read-only".to_string(),
                ))
            },
            || async { Ok(()) },
        )
        .await
        .unwrap();
        assert_eq!(source, CpuWriteSource::Privileged);
    }

    #[tokio::test]
    async fn authorization_denial_is_preserved_as_permission_error() {
        let error = with_privileged_fallback(
            || {
                Err(rog_core::RogError::PermissionDenied(
                    "read-only".to_string(),
                ))
            },
            || async {
                Err(rog_core::PrivilegedError::new(
                    rog_core::PrivilegedErrorCode::NotAuthorized,
                    "denied",
                ))
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(error, rog_core::RogError::PermissionDenied(_)));
        assert!(error.to_string().contains("denied"));
    }

    #[tokio::test]
    async fn helper_unavailable_is_a_transient_failure() {
        let error = with_privileged_fallback(
            || {
                Err(rog_core::RogError::PermissionDenied(
                    "read-only".to_string(),
                ))
            },
            || async {
                Err(rog_core::PrivilegedError::new(
                    rog_core::PrivilegedErrorCode::BackendFailure,
                    "unavailable",
                ))
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            rog_core::RogError::TemporarilyUnavailable(_)
        ));
    }

    #[tokio::test]
    async fn unsupported_cpu_control_never_uses_privileged_fallback() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let privileged_calls = AtomicUsize::new(0);
        let error = with_privileged_fallback(
            || Err(rog_core::RogError::NotSupported("hardware".to_string())),
            || async {
                privileged_calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(error, rog_core::RogError::NotSupported(_)));
        assert_eq!(privileged_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn fan_fallback_prefers_direct_and_preserves_helper_failures() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = AtomicUsize::new(0);
        let source = with_fan_privileged_fallback(
            || Ok(()),
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(source, CpuWriteSource::Direct);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let source = with_fan_privileged_fallback(
            || {
                Err(rog_core::RogError::PermissionDenied(
                    "read-only".to_string(),
                ))
            },
            || async { Ok(()) },
        )
        .await
        .unwrap();
        assert_eq!(source, CpuWriteSource::Privileged);

        for (code, permission_denied) in [
            (rog_core::PrivilegedErrorCode::NotAuthorized, true),
            (rog_core::PrivilegedErrorCode::BackendFailure, false),
        ] {
            let error = with_fan_privileged_fallback(
                || {
                    Err(rog_core::RogError::PermissionDenied(
                        "read-only".to_string(),
                    ))
                },
                || async { Err(rog_core::PrivilegedError::new(code, "failure")) },
            )
            .await
            .unwrap_err();
            assert_eq!(
                matches!(error, rog_core::RogError::PermissionDenied(_)),
                permission_denied
            );
        }
    }

    #[tokio::test]
    async fn fan_curve_recovery_helper_reports_privileged_success() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let helper_calls = AtomicUsize::new(0);
        let source = with_fan_curve_recovery(|| async {
            helper_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();

        assert_eq!(source, CpuWriteSource::Privileged);
        assert_eq!(helper_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unsupported_fan_mapping_never_calls_privileged_fallback() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let privileged_calls = AtomicUsize::new(0);
        let error = with_fan_privileged_fallback(
            || {
                Err(rog_core::RogError::NotSupported(
                    "unsafe fan mapping".to_string(),
                ))
            },
            || async {
                privileged_calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(error, rog_core::RogError::NotSupported(_)));
        assert_eq!(privileged_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn lighting_fallback_prefers_direct_then_uses_privileged_permission_route() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = AtomicUsize::new(0);
        let source = with_lighting_privileged_fallback(
            || Ok(()),
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(source, CpuWriteSource::Direct);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let source = with_lighting_privileged_fallback(
            || {
                Err(rog_core::RogError::PermissionDenied(
                    "read-only".to_string(),
                ))
            },
            || async { Ok(()) },
        )
        .await
        .unwrap();
        assert_eq!(source, CpuWriteSource::Privileged);
    }

    #[tokio::test]
    async fn lighting_authorization_denial_and_cancellation_are_readable_permission_errors() {
        for message in [
            "Administrator authorization was denied",
            "Authentication was cancelled",
        ] {
            let error = with_lighting_privileged_fallback(
                || {
                    Err(rog_core::RogError::PermissionDenied(
                        "read-only".to_string(),
                    ))
                },
                || async {
                    Err(rog_core::PrivilegedError::new(
                        rog_core::PrivilegedErrorCode::NotAuthorized,
                        message,
                    ))
                },
            )
            .await
            .unwrap_err();
            assert!(matches!(error, rog_core::RogError::PermissionDenied(_)));
            assert!(error.to_string().contains(message));
        }
    }

    #[test]
    fn missing_lighting_helper_does_not_turn_rgb_into_a_privileged_capability() {
        let status = rog_core::PrivilegedStatus::unavailable(false, true);
        assert!(!lighting_helper_ready(&status));
        let state = LightingState {
            backend: "sysfs-led".to_string(),
            backend_kind: LightingBackendKind::SysfsLed,
            capabilities: LightingCaps::default(),
            device: "asus::kbd_backlight".to_string(),
            brightness: Some(1),
            max_brightness: Some(3),
            mode: Some(LightingMode::Static),
            supports_brightness: true,
            supports_modes: true,
            supported_modes: vec![LightingMode::Off, LightingMode::Static],
            supports_rgb: false,
            rgb: None,
            secondary_rgb: None,
            supports_speed: false,
            supported_speeds: Vec::new(),
            speed: None,
            direction: None,
            supported_zones: Vec::new(),
            active_zone: None,
            writable: false,
            direct_writable: false,
            privileged_writable: false,
            authorization_required: false,
            authorization: "unavailable".to_string(),
            fallback_reason: None,
            status: "rgb_unsupported".to_string(),
            last_error: None,
            last_apply_outcome: None,
        };
        assert!(!state.supports_rgb);
        assert!(!state.privileged_writable);
    }

    fn native_lighting_test_state() -> LightingState {
        LightingState {
            backend: "native-aura-hid".to_string(),
            backend_kind: LightingBackendKind::NativeAuraHid,
            capabilities: g615jm_lighting_caps(),
            device: "ASUS ROG Keyboard".to_string(),
            brightness: None,
            max_brightness: None,
            mode: None,
            supports_brightness: false,
            supports_modes: true,
            supported_modes: g615jm_lighting_caps().supported_modes,
            supports_rgb: false,
            rgb: None,
            secondary_rgb: None,
            supports_speed: true,
            supported_speeds: vec!["Slow".to_string(), "Medium".to_string(), "Fast".to_string()],
            speed: None,
            direction: None,
            supported_zones: Vec::new(),
            active_zone: None,
            writable: false,
            direct_writable: false,
            privileged_writable: false,
            authorization_required: true,
            authorization: "not_checked".to_string(),
            fallback_reason: None,
            status: "authorization_required".to_string(),
            last_error: None,
            last_apply_outcome: None,
        }
    }

    fn ready_lighting_helper() -> rog_core::PrivilegedStatus {
        rog_core::PrivilegedStatus {
            system_bus_connected: true,
            privileged_helper_installed: true,
            privileged_helper_reachable: true,
            privileged_helper_compatible: true,
            privileged_helper_version: Some("2".to_string()),
            polkit_available: true,
            authorization_backend: "polkit".to_string(),
            authorization_state: rog_core::AuthorizationState::NotChecked,
            privileged_categories_available: vec![rog_core::PrivilegedCategory::Lighting],
        }
    }

    #[test]
    fn native_rgb_stays_read_only_before_physical_validation() {
        let mut state = native_lighting_test_state();
        apply_lighting_write_access(
            &mut state,
            None,
            false,
            &ready_lighting_helper(),
            "not_checked",
        );

        assert!(!state.writable);
        assert!(!state.privileged_writable);
        assert!(!state.authorization_required);
        assert_eq!(state.authorization, "unavailable");
    }

    #[test]
    fn native_identity_failure_preserves_independent_brightness_access() {
        let mut state = native_lighting_test_state();
        state.writable = true;
        state.capabilities.writable = true;
        state.direct_writable = true;
        state.authorization = "not_required".to_string();

        mark_native_aura_unavailable(&mut state, "aura_alias_mismatch");

        assert!(state.writable);
        assert!(state.capabilities.writable);
        assert!(state.direct_writable);
        assert_eq!(state.status, "aura_alias_mismatch");
    }

    #[test]
    fn direct_native_aura_requests_reject_before_helper_dispatch() {
        let error = require_native_aura_rgb_write_policy().unwrap_err();
        assert!(matches!(
            error,
            fdo::Error::NotSupported(ref reason)
                if reason == rog_core::NATIVE_AURA_WRITE_UNAVAILABLE_REASON
        ));
    }

    #[test]
    fn native_rgb_helper_failure_is_distinct_from_not_yet_authorized() {
        let mut incompatible = ready_lighting_helper();
        incompatible.privileged_helper_compatible = false;
        let mut no_polkit = ready_lighting_helper();
        no_polkit.polkit_available = false;
        let mut no_lighting_category = ready_lighting_helper();
        no_lighting_category.privileged_categories_available.clear();
        let cases = [
            (
                rog_core::PrivilegedStatus::unavailable(false, true),
                "helper_missing",
            ),
            (
                rog_core::PrivilegedStatus::unavailable(true, true),
                "dbus_activation_missing",
            ),
            (incompatible, "helper_incompatible"),
            (no_polkit, "polkit_missing"),
            (no_lighting_category, "lighting_category_missing"),
        ];
        for (status, expected) in cases {
            let mut state = native_lighting_test_state();
            apply_lighting_write_access(&mut state, None, false, &status, "not_checked");
            assert!(!state.writable);
            assert!(!state.privileged_writable);
            assert!(!state.authorization_required);
            assert_eq!(state.authorization, "unavailable");
            assert_eq!(lighting_unavailable_status(&status), expected);
        }

        let ready = ready_lighting_helper();
        assert_eq!(lighting_unavailable_status(&ready), "read_only");
    }

    #[tokio::test]
    async fn upower_startup_failure_preserves_local_telemetry_and_recovers() {
        let now = std::time::Instant::now();
        let (mut provider, mut retry, startup_error) =
            initialize_optional_provider(now, || async {
                Err::<FakeUpower, _>("system D-Bus unavailable")
            })
            .await;
        assert_eq!(startup_error, Some("system D-Bus unavailable".to_string()));
        assert!(provider.is_none());
        assert_eq!(retry.seconds_until_retry(now), 1);
        let early_retry = reconnect_optional_provider(&mut provider, &mut retry, now, || async {
            Err("retry was attempted too early")
        })
        .await;
        assert_eq!(early_retry, Ok(false));

        let mut telemetry = TelemetrySnapshot::empty_now(10);
        telemetry.cpu_temp_c = Some(58.0);
        telemetry.fans_rpm.insert("fan1".to_string(), 2300);
        telemetry.mem_total_bytes = Some(8_000_000);
        apply_upower_status(&mut telemetry, None);
        assert_eq!(telemetry.cpu_temp_c, Some(58.0));
        assert_eq!(telemetry.fans_rpm.get("fan1"), Some(&2300));
        assert_eq!(telemetry.mem_total_bytes, Some(8_000_000));
        assert_eq!(telemetry.power_source, None);

        let retry_at = retry.next_attempt;
        let recovered =
            reconnect_optional_provider(&mut provider, &mut retry, retry_at, || async {
                Ok::<_, &str>(FakeUpower(rog_providers::upower::UPowerStatus {
                    power_source: Some(PowerSource::Ac),
                    battery_percent: Some(80.0),
                    ac_online: Some(true),
                    battery_state: None,
                    battery_health_percent: None,
                    battery_capacity: None,
                    battery_cycle_count: None,
                    battery_charge_power_w: None,
                    battery_discharge_power_w: None,
                    battery_time_to_empty_s: None,
                    battery_time_to_full_s: None,
                    timestamp_ms: 11,
                    battery_source_sample: fake_battery_source_sample(),
                }))
            })
            .await
            .unwrap();
        assert!(recovered);
        retry.succeeded(retry_at);
        apply_upower_status(&mut telemetry, provider.as_ref().map(|provider| provider.0));
        assert_eq!(telemetry.power_source, Some(PowerSource::Ac));
        assert_eq!(telemetry.battery_percent, Some(80.0));
        assert_eq!(telemetry.cpu_temp_c, Some(58.0));
        assert_eq!(telemetry.fans_rpm.get("fan1"), Some(&2300));
    }

    #[test]
    fn battery_capacity_provider_fallback_is_atomic_and_dimension_safe() {
        let sysfs = rog_core::BatteryCapacity::new(
            5_800.0,
            5_400.0,
            rog_core::BatteryCapacityUnit::MilliampHours,
        )
        .unwrap();
        let upower =
            rog_core::BatteryCapacity::new(90.0, 84.2, rog_core::BatteryCapacityUnit::WattHours)
                .unwrap();
        let mut telemetry = TelemetrySnapshot::empty_now(10);
        telemetry.battery_capacity = Some(sysfs);
        let mut status = fake_upower_status();
        status.battery_capacity = Some(upower);
        apply_upower_status(&mut telemetry, Some(status));
        assert_eq!(telemetry.battery_capacity, Some(upower));

        telemetry.battery_capacity = Some(sysfs);
        status.battery_capacity = None;
        apply_upower_status(&mut telemetry, Some(status));
        assert_eq!(telemetry.battery_capacity, Some(sysfs));
    }

    #[test]
    fn upower_retry_backoff_is_bounded() {
        let now = std::time::Instant::now();
        let mut retry = ProviderRetry::new(now);
        for _ in 0..20 {
            retry.failed(now);
        }
        assert_eq!(retry.delay, std::time::Duration::from_secs(30));
        assert!(retry.next_attempt >= now + std::time::Duration::from_secs(30));
        assert_eq!(retry.seconds_until_retry(now), 30);
    }

    #[tokio::test]
    async fn failed_upower_reads_keep_exponential_reconnect_backoff() {
        let now = std::time::Instant::now();
        let mut provider = None;
        let mut retry = ProviderRetry::new(now);
        let mut attempt_at = now;
        let mut expected_delay = 1;

        for _ in 0..8 {
            let connected =
                reconnect_optional_provider(&mut provider, &mut retry, attempt_at, || async {
                    Ok::<_, &str>(FakeUpower(fake_upower_status()))
                })
                .await
                .unwrap();
            assert!(connected);
            assert_eq!(retry.delay, std::time::Duration::from_secs(expected_delay));

            provider = None;
            retry.failed(attempt_at);
            assert_eq!(retry.seconds_until_retry(attempt_at), expected_delay);
            expected_delay = (expected_delay * 2).min(30);
            attempt_at = retry.next_attempt;
        }
        assert_eq!(retry.delay, std::time::Duration::from_secs(30));
    }

    fn fake_upower_status() -> rog_providers::upower::UPowerStatus {
        rog_providers::upower::UPowerStatus {
            power_source: Some(PowerSource::Ac),
            battery_percent: Some(80.0),
            ac_online: Some(true),
            battery_state: None,
            battery_health_percent: None,
            battery_capacity: None,
            battery_cycle_count: None,
            battery_charge_power_w: None,
            battery_discharge_power_w: None,
            battery_time_to_empty_s: None,
            battery_time_to_full_s: None,
            timestamp_ms: 11,
            battery_source_sample: fake_battery_source_sample(),
        }
    }

    fn fake_battery_source_sample() -> rog_providers::upower::BatterySourceSample {
        rog_providers::upower::BatterySourceSample {
            source: PowerSource::Ac,
            update_time_secs: 11,
            age_at_sample_ms: 0,
            sampled_at_boottime_ms: 0,
        }
    }

    #[test]
    fn policy_rejects_missing_mismatched_or_stale_battery_source_samples() {
        let sample = fake_battery_source_sample();
        assert!(usable_battery_source_sample(
            Some(sample),
            Some(PowerSource::Ac),
            Some(0)
        ));
        assert!(!usable_battery_source_sample(
            None,
            Some(PowerSource::Ac),
            Some(0)
        ));
        assert!(!usable_battery_source_sample(
            Some(sample),
            Some(PowerSource::Battery),
            Some(0)
        ));
        assert!(!usable_battery_source_sample(
            Some(sample),
            Some(PowerSource::Ac),
            Some(60_001)
        ));
        assert!(!usable_battery_source_sample(
            Some(sample),
            Some(PowerSource::Ac),
            None
        ));
    }
}
